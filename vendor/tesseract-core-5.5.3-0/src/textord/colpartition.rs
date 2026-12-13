//! Port of textord/colpartition.{h,cpp}: the partition record (type, blob
//! membership, limits, margins, partners and columns, plus the
//! area-weighted medians colfind's spacing heuristics read) and the two
//! type enums it uses.
//!
//! Everything is in Tesseract coordinates (y up), matching `blobgrid`.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::blobgrid::GridBox;

/// `PolyBlockType` (include/tesseract/publictypes.h:51) — the partition's
/// block type. Order matters: the helpers below use ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum PolyBlockType {
    #[default]
    Unknown,
    FlowingText,
    HeadingText,
    PulloutText,
    Equation,
    InlineEquation,
    Table,
    VerticalText,
    CaptionText,
    FlowingImage,
    HeadingImage,
    PulloutImage,
    HorzLine,
    VertLine,
    Noise,
}

impl PolyBlockType {
    /// `PT_COUNT` — the number of block types, so the refinement loop can run
    /// past the last real type for its final pass.
    pub const POLY_BLOCK_TYPE_COUNT: i32 = 15;

    /// The block type at the given enum index, as the C++'s cast from int
    /// does. Indices outside the enumeration give None.
    pub fn from_index(idx: i32) -> Option<PolyBlockType> {
        Some(match idx {
            0 => PolyBlockType::Unknown,
            1 => PolyBlockType::FlowingText,
            2 => PolyBlockType::HeadingText,
            3 => PolyBlockType::PulloutText,
            4 => PolyBlockType::Equation,
            5 => PolyBlockType::InlineEquation,
            6 => PolyBlockType::Table,
            7 => PolyBlockType::VerticalText,
            8 => PolyBlockType::CaptionText,
            9 => PolyBlockType::FlowingImage,
            10 => PolyBlockType::HeadingImage,
            11 => PolyBlockType::PulloutImage,
            12 => PolyBlockType::HorzLine,
            13 => PolyBlockType::VertLine,
            14 => PolyBlockType::Noise,
            _ => return None,
        })
    }

    /// `PTIsLineType`.
    pub fn is_line_type(self) -> bool {
        matches!(self, PolyBlockType::HorzLine | PolyBlockType::VertLine)
    }

    /// `PTIsImageType`.
    pub fn is_image_type(self) -> bool {
        matches!(
            self,
            PolyBlockType::FlowingImage | PolyBlockType::HeadingImage | PolyBlockType::PulloutImage
        )
    }

    /// `PTIsTextType`.
    pub fn is_text_type(self) -> bool {
        matches!(
            self,
            PolyBlockType::FlowingText
                | PolyBlockType::HeadingText
                | PolyBlockType::PulloutText
                | PolyBlockType::CaptionText
        )
    }

    /// `PTIsVerticalTextType` — vertical text (CJK columns).
    pub fn is_vertical_text_type(self) -> bool {
        self == PolyBlockType::VerticalText
    }
}

/// `BlobRegionType` (ccstruct/blobbox.h:75) — a blob's coarse class. The
/// order matters: image/line types sort below `Unknown`, text types above.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlobRegionType {
    Noise,
    HLine,
    VLine,
    RectImage,
    PolyImage,
    #[default]
    Unknown,
    VertText,
    Text,
}

/// tabfind.h:41 — the divisor that turns a pixel width into the coarse
/// column-width units the compatibility tests compare.
pub const K_COLUMN_WIDTH_FACTOR: i32 = 20;

/// `ColumnSpanningType` (colpartition.h:47) — how a partition sits in the
/// columns, produced by `ColPartitionSet::SpanningType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnSpanningType {
    /// Strictly between columns.
    #[default]
    Noise,
    /// Strictly within a single column.
    Flowing,
    /// Spans multiple columns.
    Heading,
    /// Touches multiple columns, but doesn't span them.
    Pullout,
}

/// `BlobTextFlowType` (ccstruct/blobbox.h) — how a blob sits in the flow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlobTextFlowType {
    /// No text flow set yet.
    #[default]
    None,
    /// Flow too poor to be likely text.
    Nontext,
    /// Neighbours support flow in this direction.
    Neighbours,
    /// A weak chain of text in this direction.
    Chain,
    /// A strong chain of text in this direction.
    StrongChain,
    /// A strong chain of text that is on an image.
    TextOnImage,
    /// Leader dots/dashes: ignored by the median statistics.
    Leader,
}

impl BlobRegionType {
    /// `BLOBNBOX::IsLineType`.
    pub fn is_line(self) -> bool {
        matches!(self, BlobRegionType::HLine | BlobRegionType::VLine)
    }

    /// `BLOBNBOX::IsImageType`.
    pub fn is_image(self) -> bool {
        matches!(self, BlobRegionType::RectImage | BlobRegionType::PolyImage)
    }

    /// `BLOBNBOX::UnMergeableType`.
    pub fn is_unmergeable(self) -> bool {
        self.is_line() || self.is_image()
    }

    /// `BLOBNBOX::IsTextType`.
    pub fn is_text(self) -> bool {
        matches!(self, BlobRegionType::Text | BlobRegionType::VertText)
    }
}

use crate::ccstruct::dppoint::DPPoint;

/// `DominatesInMerge` (ccstruct/blobbox.h): LEADER always loses, otherwise
/// the enum order decides.
pub fn dominates_in_merge(t1: BlobTextFlowType, t2: BlobTextFlowType) -> bool {
    if t1 == BlobTextFlowType::Leader {
        return false;
    }
    if t2 == BlobTextFlowType::Leader {
        return true;
    }
    t1 >= t2
}

/// `BlobNeighbourDir` (ccstruct/blobbox.h:90) — the four neighbour
/// directions, in the C++ order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlobNeighbourDir {
    #[default]
    Left,
    Below,
    Right,
    Above,
}

/// `BND_COUNT` — the number of neighbour directions.
pub const BND_COUNT: usize = 4;

/// `DirOtherWay` (ccstruct/blobbox.h:103): the opposite direction.
pub fn dir_other_way(dir: BlobNeighbourDir) -> BlobNeighbourDir {
    match dir {
        BlobNeighbourDir::Left => BlobNeighbourDir::Right,
        BlobNeighbourDir::Below => BlobNeighbourDir::Above,
        BlobNeighbourDir::Right => BlobNeighbourDir::Left,
        BlobNeighbourDir::Above => BlobNeighbourDir::Below,
    }
}

/// `BlobSpecialTextType` (ccstruct/blobbox.h:93) — special character classes
/// the stroke-width grader tags and skips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlobSpecialTextType {
    /// No special handling.
    #[default]
    None,
    /// Italic style.
    Italic,
    /// Digit symbols.
    Digit,
    /// Mathematical symbols, digits excluded.
    Math,
    /// Characters with a low recognition rate.
    Unclear,
    /// Characters to skip labeling on, usually too small.
    Skip,
}

/// `TabType` (ccstruct/blobbox.h:62) — a blob's tab-stop classification.
/// Order matters: the tab logic compares against `Confirmed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum TabType {
    /// Not a tab.
    #[default]
    None,
    /// Not a tab after detailed analysis.
    Deleted,
    /// Initial designation of a tab-stop candidate.
    MaybeRagged,
    /// Initial designation of a tab-stop candidate.
    MaybeAligned,
    /// Aligned with neighbours.
    Confirmed,
    /// Detected as a vertical line.
    VLine,
}

/// The blob state the partition operations touch (`BLOBNBOX`'s fields the
/// basics use: box, flow, region type, owner).
#[derive(Clone, Copy, Debug, Default)]
pub struct PartBlob {
    pub bbox: GridBox,
    pub flow: BlobTextFlowType,
    pub region: BlobRegionType,
    /// Index of the owning partition, if claimed.
    pub owner: Option<usize>,
    /// `left_rule()`/`right_rule()`: the x of the outermost tab vector on
    /// each side (TabFind::SetBlobRuleEdges).
    pub left_rule: i32,
    pub right_rule: i32,
    /// The rules found through crossing tab vectors.
    pub left_crossing_rule: i32,
    pub right_crossing_rule: i32,
    /// `left_tab_type()`/`right_tab_type()` — the tab classification the
    /// adjacency search reads.
    pub left_tab_type: TabType,
    pub right_tab_type: TabType,
    /// `joined_to_prev()` — the blob was merged into its predecessor, so
    /// the tab finder skips it.
    pub joined_to_prev: bool,
    /// `leader_on_left()`/`leader_on_right()` — a leader (dot row) touches
    /// that side, which disqualifies the side as a tab.
    pub leader_on_left: bool,
    pub leader_on_right: bool,
    /// `vert_possible()`/`horz_possible()` — the stroke-direction flags
    /// `UniquelyVertical` reads.
    pub vert_possible: bool,
    pub horz_possible: bool,
    /// `line_crossings()` — how many rule lines cross the blob.
    pub line_crossings: i32,
    /// `neighbour(BlobNeighbourDir)` — the neighbouring blob in each
    /// direction.
    pub neighbours: [Option<usize>; BND_COUNT],
    /// `good_stroke_neighbour(BlobNeighbourDir)` — the neighbour was accepted
    /// as good stroke continuity.
    pub good_stroke_neighbours: [bool; BND_COUNT],
    /// `special_text_type()` — the special character class.
    pub special_text_type: BlobSpecialTextType,
    /// `base_char_top()`/`base_char_bottom()` — the base character's extent,
    /// recorded when the blob was recognised as a diacritic. None means no
    /// base was recorded, so the blob is not a diacritic.
    pub diacritic_base: Option<(i32, i32)>,
    /// `base_char_blob()` — the blob this one is a diacritic of.
    pub base_char_blob: Option<usize>,
    /// `horz_stroke_width()`/`vert_stroke_width()`/`area_stroke_width()` —
    /// the stroke-width measurements the neighbour search compares.
    pub horz_stroke_width: f32,
    pub vert_stroke_width: f32,
    pub area_stroke_width: f32,
    /// `cblob()` — the blob's rasterised outline. The C++ owns a `C_BLOB`
    /// pointer; the port links into the page's outline arena, and the link is
    /// only filled where an outline is genuinely read (the underline family).
    pub outline: Option<usize>,
}

impl PartBlob {
    /// `host.h:51 NearlyEqual` for the float stroke widths.
    fn nearly_equal_f(x: f64, y: f64, tolerance: f64) -> bool {
        let diff = x - y;
        diff <= tolerance && -diff <= tolerance
    }

    /// `BLOBNBOX::MatchingStrokeWidth` (blobbox.cpp:313): at least one of the
    /// horizontal and vertical stroke widths must match, and the other must
    /// match or be zero; the perimeter-based width is only consulted when
    /// both are zero.
    pub fn matching_stroke_width(
        &self,
        other: &PartBlob,
        fractional_tolerance: f64,
        constant_tolerance: f64,
    ) -> bool {
        let p_width = f64::from(self.area_stroke_width);
        let n_p_width = f64::from(other.area_stroke_width);
        let h_tolerance =
            f64::from(self.horz_stroke_width) * fractional_tolerance + constant_tolerance;
        let v_tolerance =
            f64::from(self.vert_stroke_width) * fractional_tolerance + constant_tolerance;
        let p_tolerance = p_width * fractional_tolerance + constant_tolerance;
        let h_zero = self.horz_stroke_width == 0.0 || other.horz_stroke_width == 0.0;
        let v_zero = self.vert_stroke_width == 0.0 || other.vert_stroke_width == 0.0;
        let h_ok = !h_zero
            && Self::nearly_equal_f(
                f64::from(self.horz_stroke_width),
                f64::from(other.horz_stroke_width),
                h_tolerance,
            );
        let v_ok = !v_zero
            && Self::nearly_equal_f(
                f64::from(self.vert_stroke_width),
                f64::from(other.vert_stroke_width),
                v_tolerance,
            );
        let p_ok = h_zero && v_zero && Self::nearly_equal_f(p_width, n_p_width, p_tolerance);
        p_ok || ((v_ok || h_ok) && (h_ok || h_zero) && (v_ok || v_zero))
    }

    /// `BLOBNBOX::DefiniteIndividualFlow` (blobbox.cpp:252): a blob that is
    /// far wider (or taller) than it is tall (or wide) yet has a complex
    /// outline — a joined word rather than a dash or an I — fixes its own
    /// flow direction.
    ///
    /// The C++ reads the perimeter and area from the blob's outline; the port
    /// takes them as arguments, and a non-positive perimeter means there is
    /// no outline (the C++ returns false when `cblob()` is null).
    pub fn definite_individual_flow(&mut self, perimeter: i32, area: i32) -> bool {
        const K_DEFINITE_ASPECT_RATIO: f64 = 2.0; // blobbox.cpp:45
        const K_COMPLEX_SHAPE_PERIMETER_RATIO: f64 = 1.5; // blobbox.cpp:47
        if perimeter <= 0 {
            return false; // No outline to measure.
        }
        let box_perimeter = 2 * (self.bbox.height() + self.bbox.width());
        if f64::from(self.bbox.width()) > f64::from(self.bbox.height()) * K_DEFINITE_ASPECT_RATIO {
            // Distinguish a wide joined word from a dash.
            let mut p = perimeter;
            if self.vert_stroke_width > 0.0 {
                p -= 2 * self.vert_stroke_width as i32;
            } else {
                p -= 4 * area / perimeter;
            }
            p -= 2 * self.bbox.width();
            if f64::from(p) > K_COMPLEX_SHAPE_PERIMETER_RATIO * f64::from(box_perimeter) {
                self.vert_possible = false;
                self.horz_possible = true;
                return true;
            }
        }
        if f64::from(self.bbox.height()) > f64::from(self.bbox.width()) * K_DEFINITE_ASPECT_RATIO {
            // As above, for a putative vertical word versus an I/1/l.
            let mut p = perimeter;
            if self.horz_stroke_width > 0.0 {
                p -= 2 * self.horz_stroke_width as i32;
            } else {
                p -= 4 * area / perimeter;
            }
            p -= 2 * self.bbox.height();
            if f64::from(p) > K_COMPLEX_SHAPE_PERIMETER_RATIO * f64::from(box_perimeter) {
                self.vert_possible = true;
                self.horz_possible = false;
                return true;
            }
        }
        false
    }

    /// `BLOBNBOX::ClearNeighbours` (blobbox.cpp:212): drop every neighbour
    /// reference.
    pub fn clear_neighbours(&mut self) {
        self.neighbours = [None; BND_COUNT];
        self.good_stroke_neighbours = [false; BND_COUNT];
    }

    /// `BLOBNBOX::ConfirmNoTabViolation` (blobbox.cpp:300): the two blobs are
    /// not separated by a tab stop (this is the blob-level test; the
    /// ColPartition one compares partitions).
    pub fn confirm_no_tab_violation(&self, other: &PartBlob) -> bool {
        if self.bbox.left < other.bbox.left && self.bbox.left < other.left_rule {
            return false;
        }
        if other.bbox.left < self.bbox.left && other.bbox.left < self.left_rule {
            return false;
        }
        if self.bbox.right > other.bbox.right && self.bbox.right > other.right_rule {
            return false;
        }
        if other.bbox.right > self.bbox.right && other.bbox.right > self.right_rule {
            return false;
        }
        true
    }

    /// `BLOBNBOX::IsDiacritic` (ccstruct/blobbox.h:395): the base character's
    /// recorded range differs from the blob's own box.
    pub fn is_diacritic(&self) -> bool {
        match self.diacritic_base {
            Some((top, bottom)) => top != self.bbox.top || bottom != self.bbox.bottom,
            None => false,
        }
    }

    /// `BLOBNBOX::base_char_top` (ccstruct/blobbox.h:398): the base
    /// character's top, which is the blob's own when none was recorded.
    pub fn base_char_top(&self) -> i32 {
        self.diacritic_base
            .map(|(top, _)| top)
            .unwrap_or(self.bbox.top)
    }

    /// `BLOBNBOX::base_char_bottom` (ccstruct/blobbox.h:401).
    pub fn base_char_bottom(&self) -> i32 {
        self.diacritic_base
            .map(|(_, bottom)| bottom)
            .unwrap_or(self.bbox.bottom)
    }

    /// `BLOBNBOX::neighbour` (ccstruct/blobbox.h:386).
    pub fn neighbour(&self, dir: BlobNeighbourDir) -> Option<usize> {
        self.neighbours[dir as usize]
    }

    /// `BLOBNBOX::good_stroke_neighbour` (ccstruct/blobbox.h:389).
    pub fn good_stroke_neighbour(&self, dir: BlobNeighbourDir) -> bool {
        self.good_stroke_neighbours[dir as usize]
    }

    /// `BLOBNBOX::set_neighbour` (ccstruct/blobbox.h:391).
    pub fn set_neighbour(&mut self, dir: BlobNeighbourDir, neighbour: Option<usize>, good: bool) {
        self.neighbours[dir as usize] = neighbour;
        self.good_stroke_neighbours[dir as usize] = good;
    }

    /// `BLOBNBOX::GoodTextBlob` (blobbox.cpp:224): how many directions have a
    /// good stroke neighbour.
    pub fn good_text_blob(&self) -> i32 {
        self.good_stroke_neighbours.iter().filter(|&&g| g).count() as i32
    }

    /// `BLOBNBOX::NoisyNeighbours` (blobbox.cpp:236): how many side
    /// neighbours are noise.
    pub fn noisy_neighbours(&self, blobs: &[PartBlob]) -> i32 {
        let mut count = 0;
        for (dir, _) in self.neighbours.iter().enumerate() {
            if let Some(n) = self.neighbours[dir] {
                if blobs[n].region == BlobRegionType::Noise {
                    count += 1;
                }
            }
        }
        count
    }

    /// `BLOBNBOX::NeighbourGaps` (blobbox.cpp:176): the gap to the neighbour
    /// in each direction, or INT16_MAX when there is none.
    pub fn neighbour_gaps(&self, blobs: &[PartBlob]) -> [i32; BND_COUNT] {
        let mut gaps = [i16::MAX as i32; BND_COUNT];
        for (dir, gap) in gaps.iter_mut().enumerate() {
            if let Some(n) = self.neighbours[dir] {
                let n_box = blobs[n].bbox;
                *gap = match dir {
                    // BND_LEFT and BND_RIGHT use the horizontal gap.
                    0 | 2 => self.bbox.x_gap(&n_box),
                    _ => self.bbox.y_gap(&n_box),
                };
            }
        }
        gaps
    }

    /// `BLOBNBOX::MinMaxGapsClipped` (blobbox.cpp:195): the min and max
    /// horizontal and vertical gaps, clipped so a single neighbour does not
    /// report a ridiculous gap on the other side.
    pub fn min_max_gaps_clipped(&self, blobs: &[PartBlob]) -> (i32, i32, i32, i32) {
        let max_dimension = self.bbox.width().max(self.bbox.height());
        let gaps = self.neighbour_gaps(blobs);
        let h_min =
            gaps[BlobNeighbourDir::Left as usize].min(gaps[BlobNeighbourDir::Right as usize]);
        let mut h_max =
            gaps[BlobNeighbourDir::Left as usize].max(gaps[BlobNeighbourDir::Right as usize]);
        if h_max > max_dimension && h_min < max_dimension {
            h_max = h_min;
        }
        let v_min =
            gaps[BlobNeighbourDir::Above as usize].min(gaps[BlobNeighbourDir::Below as usize]);
        let mut v_max =
            gaps[BlobNeighbourDir::Above as usize].max(gaps[BlobNeighbourDir::Below as usize]);
        if v_max > max_dimension && v_min < max_dimension {
            v_max = v_min;
        }
        (h_min, h_max, v_min, v_max)
    }

    /// `BLOBNBOX::UniquelyVertical` (ccstruct/blobbox.h:427).
    pub fn uniquely_vertical(&self) -> bool {
        self.vert_possible && !self.horz_possible
    }

    /// `BLOBNBOX::UniquelyHorizontal` (ccstruct/blobbox.h:430).
    pub fn uniquely_horizontal(&self) -> bool {
        self.horz_possible && !self.vert_possible
    }
}

/// colpartition.cpp:69-77 — the thresholds the projection verdict is blended
/// with.
const K_MIN_STRONG_TEXT_VALUE: i32 = 6;
const K_MIN_CHAIN_TEXT_VALUE: i32 = 3;
const K_HORZ_STRONG_TEXTLINE_COUNT: i32 = 8;
const K_HORZ_STRONG_TEXTLINE_HEIGHT: i32 = 10;
const K_HORZ_STRONG_TEXTLINE_ASPECT: i32 = 5;

/// `ColPartition` — the subset needed before tabfind/colfind: type, blob
/// membership and the medians `ComputeLimits` derives.
#[derive(Clone, Debug, Default)]
pub struct ColPartition {
    /// `bounding_box_` (y up); empty until `compute_limits`.
    pub bbox: GridBox,
    box_type: PolyBlockType,
    blob_type: BlobRegionType,
    /// Indices into the blob arena, in insertion order.
    pub boxes: Vec<usize>,
    pub left_margin: i32,
    pub right_margin: i32,
    pub median_bottom: i32,
    pub median_top: i32,
    pub median_left: i32,
    pub median_right: i32,
    pub median_width: i32,
    pub median_height: i32,
    /// Tab-alignment keys (`left_key_`/`right_key_`), cached by
    /// `compute_limits` unless a tab set them.
    pub left_key: i32,
    pub right_key: i32,
    pub left_key_tab: bool,
    pub right_key_tab: bool,
    /// `upper_partners_`/`lower_partners_` (colpartition.h:862): the
    /// partitions directly above and below this one, in box-left order.
    pub upper_partners: Vec<usize>,
    pub lower_partners: Vec<usize>,
    /// `vertical_` — the page's vertical direction vector.
    pub vertical: (i32, i32),
    pub flow: BlobTextFlowType,
    pub merged: bool,
    /// `first_column_`/`last_column_` — the columns this partition touches,
    /// in `SpanningType`'s numbering (real columns at 2n+1).
    pub first_column: i32,
    pub last_column: i32,
    /// `top_spacing()`/`bottom_spacing()` — the line spacing above and below,
    /// set by `LineSpacingBlocks` before the block is made.
    pub top_spacing: i32,
    pub bottom_spacing: i32,
    /// `side_step_` — the median step between the blob bottoms in the line,
    /// which the spacing margins allow for.
    pub side_step: i32,
    /// `desperately_merged_` — the partition was merged with an overlap
    /// increase, so the textlines probably need regenerating.
    pub desperately_merged: bool,
    /// `working_set_` — the working set this partition belongs to, set by
    /// `AddToWorkingSet`.
    pub working_set: Option<usize>,
    /// `good_width_`/`good_column_` — set by `SetColumnGoodness`.
    pub good_width: bool,
    pub good_column: bool,
    /// `block_owned()` — the partition was created straight from a big blob.
    pub block_owned: bool,
}

/// The C++ `TBOX()` default: a *null* box stored "inverted"
/// (`bot_left(INT16_MAX, INT16_MAX)`, `top_right(-INT16_MAX, -INT16_MAX)`,
/// rect.h:38) so a union with any real box yields that box.
impl Default for GridBox {
    fn default() -> Self {
        GridBox::empty()
    }
}

impl GridBox {
    /// `TBOX()` — the null box (left/bottom = INT16_MAX, right/top = -INT16_MAX).
    pub fn empty() -> Self {
        let m = i16::MAX as i32;
        GridBox {
            left: m,
            bottom: m,
            right: -m,
            top: -m,
        }
    }

    /// `TBOX::union` (`+=`): grow to cover both boxes.
    pub fn union(&self, other: &GridBox) -> GridBox {
        GridBox {
            left: self.left.min(other.left),
            bottom: self.bottom.min(other.bottom),
            right: self.right.max(other.right),
            top: self.top.max(other.top),
        }
    }

    /// `TBOX::area`.
    pub fn area(&self) -> i32 {
        self.width().max(0) * self.height().max(0)
    }
}

impl ColPartition {
    /// `ColPartition::ColPartition(blob_type, vertical)` (colpartition.cpp:91).
    pub fn new(blob_type: BlobRegionType, vertical: (i32, i32)) -> Self {
        ColPartition {
            left_margin: i32::MIN,
            right_margin: i32::MAX,
            median_bottom: i32::MAX,
            median_top: i32::MIN,
            median_left: i32::MAX,
            median_right: i32::MIN,
            blob_type,
            vertical,
            ..Default::default()
        }
    }

    pub fn box_type(&self) -> PolyBlockType {
        self.box_type
    }

    pub fn set_type(&mut self, t: PolyBlockType) {
        self.box_type = t;
    }

    pub fn blob_type(&self) -> BlobRegionType {
        self.blob_type
    }

    pub fn set_blob_type(&mut self, t: BlobRegionType) {
        self.blob_type = t;
    }

    pub fn is_text_type(&self) -> bool {
        self.box_type.is_text_type()
    }

    pub fn is_image_type(&self) -> bool {
        self.box_type.is_image_type()
    }

    pub fn is_line_type(&self) -> bool {
        self.box_type.is_line_type()
    }

    pub fn is_vertical_type(&self) -> bool {
        self.box_type.is_vertical_text_type()
    }

    pub fn left_margin(&self) -> i32 {
        self.left_margin
    }

    pub fn set_left_margin(&mut self, v: i32) {
        self.left_margin = v;
    }

    pub fn set_right_margin(&mut self, v: i32) {
        self.right_margin = v;
    }

    /// `AddBox`: take ownership of a blob.
    /// `ColPartition::AddBox` (colpartition.cpp:177): add a box to the
    /// partition, growing its bounds, keeping the list free of duplicates and
    /// in increasing left position. Ownership is *not* set here; `ClaimBoxes`
    /// does that.
    pub fn add_box(&mut self, blobs: &[PartBlob], idx: usize) {
        let boxed = blobs[idx].bbox;
        self.bbox = self.bbox.union(&boxed);
        if !self.boxes.contains(&idx) {
            let pos = self
                .boxes
                .partition_point(|&b| blobs[b].bbox.left <= boxed.left);
            self.boxes.insert(pos, idx);
        }
        // The C++ re-derives the edges' sort keys from the box every time a box
        // is added, for whichever side is not tab-derived (colpartition.cpp:202).
        // Without this the keys stay zero, every `LeftAtY`/`RightAtY` reads zero,
        // and the column geometry built on the keys collapses — which is how the
        // no-tab-stop path lost its partitions entirely.
        if !self.left_key_tab {
            self.left_key = self.box_left_key();
        }
        if !self.right_key_tab {
            self.right_key = self.box_right_key();
        }
    }

    /// `BoxLeftKey`/`BoxRightKey` (colpartition.h:332): the sort key of the
    /// box's left/right edge at mid height.
    pub fn box_left_key(&self) -> i32 {
        self.sort_key(self.bbox.left, self.mid_y())
    }

    pub fn box_right_key(&self) -> i32 {
        self.sort_key(self.bbox.right, self.mid_y())
    }

    /// `ColPartition::SortKey(x, y)` (colpartition.h:316).
    pub fn sort_key(&self, x: i32, y: i32) -> i32 {
        crate::textord::tabvector::TabVector::sort_key_for(self.vertical, x, y)
    }

    /// `ColPartition::CopyLeftTab` (colpartition.cpp:552): adopt `src`'s
    /// left tab — its key when it has one, otherwise the box edge becomes
    /// the key — and widen the margin when the box moved past it.
    pub fn copy_left_tab(&mut self, src: &ColPartition, take_box: bool) {
        self.left_key_tab = if take_box { false } else { src.left_key_tab };
        if self.left_key_tab {
            self.left_key = src.left_key;
        } else {
            self.bbox.left = self.x_at_y(src.box_left_key(), self.mid_y());
            self.left_key = self.box_left_key();
        }
        if self.left_margin > self.bbox.left {
            self.left_margin = src.left_margin;
        }
    }

    /// `ColPartition::CopyRightTab` (colpartition.cpp:568) — the mirror of
    /// `copy_left_tab`.
    pub fn copy_right_tab(&mut self, src: &ColPartition, take_box: bool) {
        self.right_key_tab = if take_box { false } else { src.right_key_tab };
        if self.right_key_tab {
            self.right_key = src.right_key;
        } else {
            self.bbox.right = self.x_at_y(src.box_right_key(), self.mid_y());
            self.right_key = self.box_right_key();
        }
        if self.right_margin < self.bbox.right {
            self.right_margin = src.right_margin;
        }
    }

    /// `KeyWidth(left_key, right_key)` (colpartition.h:324): the column
    /// width between two sort keys.
    pub fn key_width(&self, left_key: i32, right_key: i32) -> i32 {
        (right_key - left_key) / self.vertical.1
    }

    /// `ColumnWidth()`: the width between this partition's left and right
    /// keys.
    pub fn column_width(&self) -> i32 {
        self.key_width(self.left_key, self.right_key)
    }

    /// `ColPartition::MakeLinePartition` (colpartition.cpp:161): a partition
    /// standing for a single rule line, with the medians taken from the line
    /// itself and the keys on the box edges.
    #[allow(clippy::too_many_arguments)]
    pub fn make_line_partition(
        blob_type: BlobRegionType,
        vertical: (i32, i32),
        left: i32,
        bottom: i32,
        right: i32,
        top: i32,
    ) -> ColPartition {
        let mut part = ColPartition::new(blob_type, vertical);
        part.bbox = GridBox {
            left,
            bottom,
            right,
            top,
        };
        part.median_bottom = bottom;
        part.median_top = top;
        part.median_height = top - bottom;
        part.median_left = left;
        part.median_right = right;
        part.median_width = right - left;
        part.left_key = part.box_left_key();
        part.right_key = part.box_right_key();
        part
    }

    /// `SetColumnGoodness` (colpartition.cpp:1105): record whether the width
    /// is a frequent one (the callback's verdict) and whether this is a
    /// tabbed text column.
    pub fn set_column_goodness(&mut self, width_is_good: bool) {
        self.good_width = width_is_good;
        self.good_column =
            self.blob_type == BlobRegionType::Text && self.left_key_tab && self.right_key_tab;
    }

    /// `ShallowCopy` (colpartition.cpp:225): the basic attributes only — no
    /// boxes, partners or constraints. `ColPartitionSet::Copy` uses it.
    pub fn shallow_copy(&self) -> ColPartition {
        let mut p = self.clone();
        p.boxes = Vec::new();
        p
    }

    /// `ColPartition::IsInSameColumnAs` (colpartition.cpp:2268): the column
    /// ranges overlap, so neither partition is wholly beside the other. Only
    /// meaningful once `set_partition_type_from_columns` has run on both.
    pub fn is_in_same_column_as(&self, part: &ColPartition) -> bool {
        // Overlap does not occur when last < part.first or first > part.last;
        // this is DeMorgan applied to that.
        self.last_column >= part.first_column && self.first_column <= part.last_column
    }

    /// `ColPartition::MatchingColumns` (colpartition.cpp:2635): the left and
    /// right edges at the mean mid-y match within one coarse column-width
    /// unit.
    pub fn matching_columns(&self, other: &ColPartition) -> bool {
        let y = (self.mid_y() + other.mid_y()) / 2;
        let near = |a: i32, b: i32| (a - b).abs() <= 1;
        near(
            other.left_at_y(y) / K_COLUMN_WIDTH_FACTOR,
            self.left_at_y(y) / K_COLUMN_WIDTH_FACTOR,
        ) && near(
            other.right_at_y(y) / K_COLUMN_WIDTH_FACTOR,
            self.right_at_y(y) / K_COLUMN_WIDTH_FACTOR,
        )
    }

    /// `ColPartition::ComputeLimits` (colpartition.cpp): the blob union plus
    /// the area-weighted medians of the box edges; image partitions take the
    /// bounding box itself. Leader blobs are excluded from the medians once
    /// a non-leader blob exists.
    pub fn compute_limits(&mut self, blobs: &[PartBlob]) {
        let mut bbox = GridBox::empty();
        let mut non_leader_count = 0usize;
        for &b in &self.boxes {
            let boxed = blobs[b].bbox;
            bbox = bbox.union(&boxed);
            if blobs[b].flow != BlobTextFlowType::Leader {
                non_leader_count += 1;
            }
        }
        if self.boxes.is_empty() {
            bbox = GridBox {
                left: self.left_margin,
                right: self.right_margin,
                bottom: 0,
                top: 0,
            };
        }
        self.bbox = bbox;
        if !self.left_key_tab {
            self.left_key = self.box_left_key();
        }
        if !self.right_key_tab {
            self.right_key = self.box_right_key();
        }
        if self.boxes.is_empty() {
            return;
        }
        if self.is_image_type()
            || self.blob_type == BlobRegionType::RectImage
            || self.blob_type == BlobRegionType::PolyImage
        {
            self.median_top = bbox.top;
            self.median_bottom = bbox.bottom;
            self.median_height = bbox.height();
            self.median_left = bbox.left;
            self.median_right = bbox.right;
            self.median_width = bbox.width();
            return;
        }

        // Area-weighted statistics over the blob boxes.
        let mut top_stats = Stats::new(bbox.bottom, bbox.top);
        let mut bottom_stats = Stats::new(bbox.bottom, bbox.top);
        let mut height_stats = Stats::new(0, bbox.height());
        let mut left_stats = Stats::new(bbox.left, bbox.right);
        let mut right_stats = Stats::new(bbox.left, bbox.right);
        let mut width_stats = Stats::new(0, bbox.width());
        for &b in &self.boxes {
            let blob = &blobs[b];
            if non_leader_count == 0 || blob.flow != BlobTextFlowType::Leader {
                let area = blob.bbox.area();
                top_stats.add(blob.bbox.top, area);
                bottom_stats.add(blob.bbox.bottom, area);
                height_stats.add(blob.bbox.height(), area);
                left_stats.add(blob.bbox.left, area);
                right_stats.add(blob.bbox.right, area);
                width_stats.add(blob.bbox.width(), area);
            }
        }
        // C++: static_cast<int>(stat.median() + 0.5) — truncation after the
        // half-step, so use floor for positive medians.
        let round = |v: f64| (v + 0.5).floor() as i32;
        self.median_top = round(top_stats.median());
        self.median_bottom = round(bottom_stats.median());
        self.median_height = round(height_stats.median());
        self.median_left = round(left_stats.median());
        self.median_right = round(right_stats.median());
        self.median_width = round(width_stats.median());
    }

    /// `ColPartition::IsLegal` (colpartition.cpp:364): the box and margins
    /// are consistent and the keys sit outside the box edges.
    pub fn is_legal(&self) -> bool {
        if self.bbox.left > self.bbox.right {
            return false; // Bounding box invalid.
        }
        if self.left_margin > self.bbox.left || self.right_margin < self.bbox.right {
            return false; // Margins invalid.
        }
        if self.left_key > self.box_left_key() || self.right_key < self.box_right_key() {
            return false; // Keys inside the box.
        }
        true
    }

    /// `BLOBNBOX::IsTextType` — the *blob* region type is text (distinct
    /// from `is_text_type`, which tests the partition's block type).
    pub fn is_text_blob_type(&self) -> bool {
        matches!(
            self.blob_type,
            BlobRegionType::Text | BlobRegionType::VertText
        )
    }

    /// `ColPartition::VSignificantCoreOverlap` (colpartition.h:390): the
    /// median overlap is more than a third of the smaller median height.
    pub fn v_significant_core_overlap(&self, other: &ColPartition) -> bool {
        if self.median_bottom == i32::MAX || other.median_bottom == i32::MAX {
            return false;
        }
        let overlap = self.v_core_overlap(other);
        let height =
            (self.median_top - self.median_bottom).min(other.median_top - other.median_bottom);
        overlap * 3 > height
    }

    /// `ColPartition::WithinSameMargins` (colpartition.h:401): true when the two
    /// partitions can be combined without putting a horizontal step in either
    /// edge of the resulting block.
    pub fn within_same_margins(&self, other: &ColPartition) -> bool {
        self.left_margin <= other.bbox.left
            && self.bbox.left >= other.left_margin
            && self.bbox.right <= other.right_margin
            && self.right_margin >= other.bbox.right
    }

    /// `ColPartition::TypesMatch` (colpartition.h:409).
    pub fn types_match(&self, other: &ColPartition) -> bool {
        Self::types_match_types(self.blob_type, other.blob_type)
    }

    /// `ColPartition::TypesMatch` (static): same type or one unknown, and
    /// neither is a line.
    pub fn types_match_types(t1: BlobRegionType, t2: BlobRegionType) -> bool {
        (t1 == t2 || t1 == BlobRegionType::Unknown || t2 == BlobRegionType::Unknown)
            && !t1.is_line()
            && !t2.is_line()
    }

    /// `ColPartition::IsUnMergeableType` (colpartition.h:449).
    pub fn is_unmergeable_type(&self) -> bool {
        self.blob_type.is_unmergeable() || self.box_type == PolyBlockType::Noise
    }

    /// `ColPartition::Absorb` (colpartition.cpp:674): take over `other`'s
    /// boxes, margins, keys, flow and type, then re-sort the boxes and
    /// recompute the limits.
    ///
    /// The C++ also re-points the partner lists, which arrive with the
    /// partition-linking pass.
    pub fn absorb(
        &mut self,
        other: &ColPartition,
        blobs: &[PartBlob],
        width_is_good: Option<&dyn Fn(i32) -> bool>,
    ) {
        // Merge the box lists, keeping a single copy of each.
        for &bi in other.boxes.iter() {
            if !self.boxes.contains(&bi) {
                self.boxes.push(bi);
            }
        }
        self.left_margin = self.left_margin.min(other.left_margin);
        self.right_margin = self.right_margin.max(other.right_margin);
        if other.left_key < self.left_key {
            self.left_key = other.left_key;
            self.left_key_tab = other.left_key_tab;
        }
        if other.right_key > self.right_key {
            self.right_key = other.right_key;
            self.right_key_tab = other.right_key_tab;
        }
        // Dominant flows stay.
        if !dominates_in_merge(self.flow, other.flow) {
            self.flow = other.flow;
            self.blob_type = other.blob_type;
        }
        // SetBlobTypes: the blobs take this partition's flow and type, except
        // the leaders, which keep theirs.
        if self.is_vertical_type() {
            self.boxes
                .sort_by(|&a, &b| blobs[a].bbox.bottom.cmp(&blobs[b].bbox.bottom));
        } else {
            self.boxes
                .sort_by(|&a, &b| blobs[a].bbox.left.cmp(&blobs[b].bbox.left));
        }
        self.compute_limits(blobs);
        if let Some(cb) = width_is_good {
            let good = cb(self.column_width());
            self.set_column_goodness(good);
        }
    }

    /// `ColPartition::LeftBlobRule` (colpartition.cpp:580): the left rule of
    /// the leftmost blob.
    pub fn left_blob_rule(&self, blobs: &[PartBlob]) -> i32 {
        debug_assert!(!self.boxes.is_empty(), "partition has no blobs");
        self.boxes.first().map(|&b| blobs[b].left_rule).unwrap_or(0)
    }

    /// `ColPartition::RightBlobRule` (colpartition.cpp:585): the right rule
    /// of the rightmost blob.
    pub fn right_blob_rule(&self, blobs: &[PartBlob]) -> i32 {
        debug_assert!(!self.boxes.is_empty(), "partition has no blobs");
        self.boxes.last().map(|&b| blobs[b].right_rule).unwrap_or(0)
    }

    /// `ColPartition::ConfirmNoTabViolation` (colpartition.cpp:437): false
    /// when merging would violate a tab stop's rule edge.
    pub fn confirm_no_tab_violation(&self, other: &ColPartition, blobs: &[PartBlob]) -> bool {
        if self.bbox.right < other.bbox.left && self.bbox.right < other.left_blob_rule(blobs) {
            return false;
        }
        if other.bbox.right < self.bbox.left && other.bbox.right < self.left_blob_rule(blobs) {
            return false;
        }
        if self.bbox.left > other.bbox.right && self.bbox.left > other.right_blob_rule(blobs) {
            return false;
        }
        if other.bbox.left > self.bbox.right && other.bbox.left > self.right_blob_rule(blobs) {
            return false;
        }
        true
    }

    /// `ColPartition::ClaimBoxes` (colpartition.cpp:263): take ownership of
    /// the blobs. `owner` is this partition's index in the caller's arena.
    pub fn claim_boxes(&self, blobs: &mut [PartBlob], owner: usize) {
        for &bi in &self.boxes {
            blobs[bi].owner = Some(owner);
        }
    }

    /// `ColPartition::SetRegionAndFlowTypesFromProjectionValue`
    /// (colpartition.cpp:1241): set the flow and blob type from the textline
    /// projection's verdict, blended with the blobs' own evidence.
    pub fn set_region_and_flow_types_from_projection_value(
        &mut self,
        value: i32,
        blobs: &[PartBlob],
    ) {
        let mut blob_count = 0;
        let mut noisy_count = 0;
        let mut hline_count = 0;
        let mut vline_count = 0;
        for &bi in &self.boxes {
            blob_count += 1;
            noisy_count += blobs[bi].noisy_neighbours(blobs);
            if blobs[bi].region == BlobRegionType::HLine {
                hline_count += 1;
            }
            if blobs[bi].region == BlobRegionType::VLine {
                vline_count += 1;
            }
        }
        self.flow = BlobTextFlowType::Neighbours;
        self.blob_type = BlobRegionType::Unknown;
        if hline_count > vline_count {
            self.flow = BlobTextFlowType::None;
            self.blob_type = BlobRegionType::HLine;
        } else if vline_count > hline_count {
            self.flow = BlobTextFlowType::None;
            self.blob_type = BlobRegionType::VLine;
        } else if !(-1..=1).contains(&value) {
            let (long_side, short_side);
            if value > 0 {
                long_side = self.bbox.width();
                short_side = self.bbox.height();
                self.blob_type = BlobRegionType::Text;
            } else {
                long_side = self.bbox.height();
                short_side = self.bbox.width();
                self.blob_type = BlobRegionType::VertText;
            }
            // Blend the old metrics with the input value, letting a strong
            // indication flip the chain levels.
            let mut strong_score = i32::from(blob_count >= K_HORZ_STRONG_TEXTLINE_COUNT);
            if short_side > K_HORZ_STRONG_TEXTLINE_HEIGHT {
                strong_score += 1;
            }
            if short_side * K_HORZ_STRONG_TEXTLINE_ASPECT < long_side {
                strong_score += 1;
            }
            if value.abs() >= K_MIN_STRONG_TEXT_VALUE {
                self.flow = BlobTextFlowType::StrongChain;
            } else if value.abs() >= K_MIN_CHAIN_TEXT_VALUE {
                self.flow = BlobTextFlowType::Chain;
            } else {
                self.flow = BlobTextFlowType::Neighbours;
            }
            if self.flow == BlobTextFlowType::Chain && strong_score == 3 {
                self.flow = BlobTextFlowType::StrongChain;
            }
            if self.flow == BlobTextFlowType::StrongChain && value < 0 && strong_score < 2 {
                self.flow = BlobTextFlowType::Chain;
            }
        }
        if self.flow == BlobTextFlowType::Neighbours && noisy_count >= blob_count {
            // Noisy neighbours dominate.
            self.flow = BlobTextFlowType::Nontext;
            self.blob_type = BlobRegionType::Noise;
        }
    }

    /// `ColPartition::SetBlobTypes` (colpartition.cpp:1325): push this
    /// partition's flow and blob type onto its blobs, never overwriting a
    /// leader's flow, which later passes need to recognise.
    pub fn set_blob_types(&self, blobs: &mut [PartBlob]) {
        for &bi in &self.boxes {
            if blobs[bi].flow != BlobTextFlowType::Leader {
                blobs[bi].flow = self.flow;
            }
            blobs[bi].region = self.blob_type;
        }
    }

    /// `ColPartition::OKMergeOverlap` (colpartition.cpp:773): true when
    /// merging merge1 with merge2 keeps their combined box clear of this
    /// partition's median bounds, within the allowed box overlap.
    pub fn ok_merge_overlap(
        &self,
        merge1: &ColPartition,
        merge2: &ColPartition,
        ok_box_overlap: i32,
    ) -> bool {
        // Vertical partitions are not allowed to be involved.
        if self.is_vertical_type() || merge1.is_vertical_type() || merge2.is_vertical_type() {
            return false;
        }
        // The merging partitions must strongly overlap each other.
        if !merge1.v_significant_core_overlap(merge2) {
            return false;
        }
        // The merged box must not overlap the median bounds of this.
        let merged_box = merge1.bbox.union(&merge2.bbox);
        if merged_box.bottom < self.median_top
            && merged_box.top > self.median_bottom
            && merged_box.bottom < self.bbox.top - ok_box_overlap
            && merged_box.top > self.bbox.bottom + ok_box_overlap
        {
            return false; // Excessive box overlap.
        }
        true
    }

    /// `ColPartition::IsHorizontalType` (colpartition.h:445): a definite
    /// horizontal type.
    pub fn is_horizontal_type(&self) -> bool {
        matches!(self.blob_type, BlobRegionType::Text | BlobRegionType::HLine)
    }

    /// `ColPartition::MakeBigPartition` (colpartition.cpp:129): isolate a big
    /// blob in its own partition — an unknown type, no flow — and let it own
    /// the blob. Used for drop caps, touching characters and rule residue.
    pub fn make_big_partition(
        blobs: &mut [PartBlob],
        box_idx: usize,
        owner: usize,
    ) -> ColPartition {
        blobs[box_idx].owner = None;
        let mut single = ColPartition::new(BlobRegionType::Unknown, (0, 1));
        single.flow = BlobTextFlowType::None;
        single.add_box(blobs, box_idx);
        single.compute_limits(blobs);
        single.claim_boxes(blobs, owner);
        single.set_blob_types(blobs);
        single.block_owned = true;
        single
    }

    /// `ColPartition::MarkAsLeaderIfMonospaced` (colpartition.cpp:1131):
    /// recognise a partition of evenly spaced dashes as a leader. Every blob
    /// first gets the neighbour flow; when the gap statistics are tight enough
    /// a dynamic-programming cut decides whether the row is a leader, and the
    /// blobs (minus any end blob spaced too widely) become text-leader blobs.
    ///
    /// Faithfully follows the C++ as written: the per-blob projection
    /// histogram adds the blob's height to the entry at its *left* index for
    /// every x it spans (`projection[left - part_left]`), so each blob
    /// contributes width × height at one point.
    pub fn mark_as_leader_if_monospaced(&mut self, blobs: &mut [PartBlob]) -> bool {
        // colpartition.cpp:63-67.
        const K_MAX_LEADER_GAP_FRACTION_OF_MAX: f64 = 0.25;
        const K_MAX_LEADER_GAP_FRACTION_OF_MIN: f64 = 0.5;
        const K_MIN_LEADER_COUNT: i32 = 5;
        let part_width = self.bbox.width();
        if self.boxes.is_empty() {
            return false;
        }
        let mut result = false;
        let mut gap_stats = Stats::new(0, part_width - 1);
        let mut width_stats = Stats::new(0, part_width - 1);
        blobs[self.boxes[0]].flow = BlobTextFlowType::Neighbours;
        width_stats.add(self.blob_box(blobs, 0).width(), 1);
        let mut blob_count = 1;
        for i in 1..self.boxes.len() {
            let prev_right = self.blob_box(blobs, i - 1).right;
            let boxed = self.blob_box(blobs, i);
            gap_stats.add(boxed.left - prev_right, 1);
            width_stats.add(boxed.width(), 1);
            let b = self.boxes[i];
            blobs[b].flow = BlobTextFlowType::Neighbours;
            blob_count += 1;
        }
        let median_gap = gap_stats.median();
        let median_width = width_stats.median();
        let max_width = median_gap.max(median_width);
        let min_width = median_gap.min(median_width);
        let gap_iqr = gap_stats.ile(0.75) - gap_stats.ile(0.25);
        if gap_iqr < max_width * K_MAX_LEADER_GAP_FRACTION_OF_MAX
            && gap_iqr < min_width * K_MAX_LEADER_GAP_FRACTION_OF_MIN
            && blob_count >= K_MIN_LEADER_COUNT
        {
            // Stable enough to be called a leader: check the widths with a
            // dynamic-programming cut.
            let offset = (gap_iqr * 2.0).ceil() as i32;
            let mut min_step = (median_gap + median_width + 0.5) as i32;
            let max_step = min_step + offset;
            min_step -= offset;
            let part_left = self.bbox.left - min_step / 2;
            let proj_len = (part_width + min_step).max(0) as usize;
            let mut projection: Vec<DPPoint> = vec![DPPoint::new(); proj_len];
            for &b in &self.boxes {
                let boxed =
                    self.blob_box(blobs, self.boxes.iter().position(|&x| x == b).unwrap_or(0));
                let idx = (boxed.left - part_left) as usize;
                if idx < projection.len() {
                    for _ in boxed.left..boxed.right {
                        projection[idx].add_local_cost(boxed.height());
                    }
                }
            }
            if let Some(end) = DPPoint::solve(min_step, max_step, &mut projection) {
                if projection[end].total_cost() < blob_count {
                    // Good enough: call it a leader.
                    result = true;
                    let n = self.boxes.len();
                    let mut kept: Vec<usize> = Vec::new();
                    let mut modified_blob_list = false;
                    for (i, &b) in self.boxes.iter().enumerate() {
                        let boxed = blobs[b].bbox;
                        if i == 0 && n > 1 {
                            // Don't mark a first blob spaced too widely.
                            let gap = blobs[self.boxes[1]].bbox.left - boxed.right;
                            if boxed.width() + gap > max_step {
                                modified_blob_list = true;
                                continue;
                            }
                        }
                        if i + 1 == n && n > 1 {
                            // Don't mark a last blob spaced too widely.
                            let gap = boxed.left - blobs[self.boxes[n - 2]].bbox.right;
                            if boxed.width() + gap > max_step {
                                modified_blob_list = true;
                                break;
                            }
                        }
                        blobs[b].region = BlobRegionType::Text;
                        blobs[b].flow = BlobTextFlowType::Leader;
                        kept.push(b);
                    }
                    if modified_blob_list {
                        self.boxes = kept;
                        self.compute_limits(blobs);
                    }
                    self.blob_type = BlobRegionType::Text;
                    self.flow = BlobTextFlowType::Leader;
                }
            }
        }
        result
    }

    /// The box of the `i`th blob of this partition.
    fn blob_box(&self, blobs: &[PartBlob], i: usize) -> GridBox {
        blobs[self.boxes[i]].bbox
    }

    /// `ColPartition::IsEmpty` — no blobs.
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    /// `ColPartition::OKDiacriticMerge` (colpartition.cpp:486): every blob in
    /// this partition must be a diacritic whose base character's vertical
    /// range lies inside the candidate's median range.
    pub fn ok_diacritic_merge(&self, candidate: &ColPartition, blobs: &[PartBlob]) -> bool {
        let mut min_top = i32::MAX;
        let mut max_bottom = -i32::MAX;
        for &bi in &self.boxes {
            let blob = &blobs[bi];
            if !blob.is_diacritic() {
                return false; // All blobs must have diacritic bases.
            }
            if blob.base_char_top() < min_top {
                min_top = blob.base_char_top();
            }
            if blob.base_char_bottom() > max_bottom {
                max_bottom = blob.base_char_bottom();
            }
        }
        // The intersection of the base characters' ranges must overlap the
        // candidate's median range.
        min_top > candidate.median_bottom && max_bottom < candidate.median_top
    }

    /// `ColPartition::RemoveBox` (colpartition.cpp:216): drop a blob from this
    /// partition and recompute its limits.
    pub fn remove_box(&mut self, blobs: &[PartBlob], idx: usize) {
        if let Some(pos) = self.boxes.iter().position(|&b| b == idx) {
            self.boxes.remove(pos);
            self.compute_limits(blobs);
        }
    }

    /// `ColPartition::BiggestBox` (colpartition.cpp:229): the tallest box
    /// measured across the presumed flow of text — the widest one for a
    /// vertical partition.
    pub fn biggest_box(&self, blobs: &[PartBlob]) -> Option<usize> {
        let vertical = self.is_vertical_type();
        let mut biggest: Option<usize> = None;
        for &b in &self.boxes {
            match biggest {
                None => biggest = Some(b),
                Some(cur) => {
                    let (b_box, c_box) = (blobs[b].bbox, blobs[cur].bbox);
                    let better = if vertical {
                        b_box.width() > c_box.width()
                    } else {
                        b_box.height() > c_box.height()
                    };
                    if better {
                        biggest = Some(b);
                    }
                }
            }
        }
        biggest
    }

    /// `ColPartition::BoundsWithoutBox` (colpartition.cpp:250): the union of
    /// every box except the given one.
    pub fn bounds_without_box(&self, blobs: &[PartBlob], excluded: usize) -> GridBox {
        let mut result = GridBox::empty();
        for &b in &self.boxes {
            if b != excluded {
                result = result.union(&blobs[b].bbox);
            }
        }
        result
    }

    /// `ColPartition::OverlapSplitBlob` (colpartition.cpp:808): the first blob
    /// to send to the second half so that the overlap with `boxed` shrinks.
    /// None when the partition has a single box or nothing conflicts.
    pub fn overlap_split_blob(&self, blobs: &[PartBlob], boxed: &GridBox) -> Option<usize> {
        if self.boxes.len() <= 1 {
            return None;
        }
        let mut left_box = blobs[self.boxes[0]].bbox;
        for &b in self.boxes.iter().skip(1) {
            left_box = left_box.union(&blobs[b].bbox);
            if left_box.overlaps(boxed) {
                return Some(b);
            }
        }
        None
    }

    /// `ColPartition::SplitAtBlob` (colpartition.cpp:828): split so the given
    /// blob and everything after it forms the returned right half.
    pub fn split_at_blob(&mut self, blobs: &[PartBlob], split_blob: usize) -> Option<ColPartition> {
        let mut keep: Vec<usize> = Vec::new();
        let mut moved: Vec<usize> = Vec::new();
        let mut seen = false;
        for &b in &self.boxes {
            if b == split_blob {
                seen = true;
            }
            if seen {
                moved.push(b);
            } else {
                keep.push(b);
            }
        }
        if !seen || moved.is_empty() {
            return None;
        }
        let mut split_part = self.shallow_copy();
        split_part.boxes = moved;
        self.boxes = keep;
        self.right_key_tab = false;
        split_part.left_key_tab = false;
        self.compute_limits(blobs);
        split_part.compute_limits(blobs);
        Some(split_part)
    }

    /// `ColPartition::CountOverlappingBoxes` (colpartition.cpp:1010): how many
    /// of the partition's blobs overlap the box.
    pub fn count_overlapping_boxes(&self, blobs: &[PartBlob], boxed: &GridBox) -> i32 {
        self.boxes
            .iter()
            .filter(|&&b| boxed.overlaps(&blobs[b].bbox))
            .count() as i32
    }

    /// `ColPartition::ReleaseNonLeaderBoxes` (colpartition.cpp:306): drop every
    /// box that is not a leader, releasing the ones this partition owns, and
    /// become a leader partition when any box survives. Returns false when
    /// nothing is left, so the caller can discard the partition.
    pub fn release_non_leader_boxes(&mut self, blobs: &mut [PartBlob], owner: usize) -> bool {
        let mut kept: Vec<usize> = Vec::new();
        for &b in &self.boxes {
            if blobs[b].flow != BlobTextFlowType::Leader {
                if blobs[b].owner == Some(owner) {
                    blobs[b].owner = None;
                }
            } else {
                kept.push(b);
            }
        }
        if kept.is_empty() {
            self.boxes.clear();
            return false;
        }
        self.boxes = kept;
        self.flow = BlobTextFlowType::Leader;
        self.compute_limits(blobs);
        true
    }

    /// `ColPartition::SetLeftTab` (colpartition.cpp:525): adopt the tab
    /// vector's sort key when it is at or left of the box's left edge, and
    /// fall back to the box edge otherwise. None means no vector was found.
    pub fn set_left_tab(&mut self, tab_sort_key: Option<i32>) {
        self.left_key_tab = match tab_sort_key {
            Some(key) => {
                self.left_key = key;
                key <= self.box_left_key()
            }
            None => false,
        };
        if !self.left_key_tab {
            self.left_key = self.box_left_key();
        }
    }

    /// `ColPartition::SetRightTab` (colpartition.cpp:538): the mirror image of
    /// `set_left_tab` at the box's right edge.
    pub fn set_right_tab(&mut self, tab_sort_key: Option<i32>) {
        self.right_key_tab = match tab_sort_key {
            Some(key) => {
                self.right_key = key;
                key >= self.box_right_key()
            }
            None => false,
        };
        if !self.right_key_tab {
            self.right_key = self.box_right_key();
        }
    }

    /// `ColPartition::SingletonPartner` (colpartition.cpp:664): the partner in
    /// the given direction when there is exactly one, None otherwise.
    pub fn singleton_partner(&self, upper: bool) -> Option<usize> {
        let partners = if upper {
            &self.upper_partners
        } else {
            &self.lower_partners
        };
        if partners.len() == 1 {
            Some(partners[0])
        } else {
            None
        }
    }

    /// `ColPartition::TypesSimilar` (colpartition.h:418): the two block types are
    /// the same, or one is flowing text and the other an inline equation.
    pub fn types_similar(type1: PolyBlockType, type2: PolyBlockType) -> bool {
        type1 == type2
            || (type1 == PolyBlockType::FlowingText && type2 == PolyBlockType::InlineEquation)
            || (type2 == PolyBlockType::FlowingText && type1 == PolyBlockType::InlineEquation)
    }

    /// `ColPartition::RemovePartner` (colpartition.cpp:653): take the partner out
    /// of this partition's list in the given direction. The C++ leaves the reverse
    /// link to its caller, which is what `refine_partners_by_type` does.
    pub fn remove_partner(parts: &mut [ColPartition], this: usize, upper: bool, partner: usize) {
        let list = if upper {
            &mut parts[this].upper_partners
        } else {
            &mut parts[this].lower_partners
        };
        if let Some(pos) = list.iter().position(|&p| p == partner) {
            list.remove(pos);
        }
    }

    /// `ColPartition::RefinePartnersByOverlap` (colpartition.cpp:2167): keep only
    /// the partner with the best horizontal overlap with this partition, and
    /// remove every other from both sides.
    pub fn refine_partners_by_overlap(parts: &mut [ColPartition], this: usize, upper: bool) {
        let partners = if upper {
            parts[this].upper_partners.clone()
        } else {
            parts[this].lower_partners.clone()
        };
        if partners.is_empty() {
            return;
        }
        let this_box = parts[this].bbox;
        let mut best_partner = partners[0];
        let mut best_overlap = 0;
        // Find the partner with the best overlap.
        for &p in &partners {
            let p_box = parts[p].bbox;
            let overlap = this_box.right.min(p_box.right) - this_box.left.max(p_box.left);
            if overlap > best_overlap {
                best_overlap = overlap;
                best_partner = p;
            }
        }
        // Keep only the best partner.
        for &p in &partners {
            if p != best_partner {
                Self::remove_partner(parts, p, !upper, this);
                Self::remove_partner(parts, this, upper, p);
            }
        }
    }

    /// `ColPartition::RefinePartnerShortcuts` (colpartition.cpp:2064): remove the
    /// transitive partnerships — this<->a, a<->b and this<->b leaves this<->b out,
    /// giving a clean chain — and drop a partner that lists this in return, since
    /// this then has multiple partners. Repeats until nothing changes.
    pub fn refine_partner_shortcuts(parts: &mut [ColPartition], this: usize, upper: bool) {
        loop {
            let partners = if upper {
                parts[this].upper_partners.clone()
            } else {
                parts[this].lower_partners.clone()
            };
            if partners.len() <= 1 {
                return;
            }
            let mut done_any = false;
            'outer: for &a in &partners {
                // Check a's partners against all of this's partners.
                let a_list = if upper {
                    parts[a].upper_partners.clone()
                } else {
                    parts[a].lower_partners.clone()
                };
                for &b1 in &a_list {
                    if b1 == this {
                        // a lists this in return, so this has multiple partners.
                        Self::remove_partner(parts, this, upper, a);
                        Self::remove_partner(parts, a, !upper, this);
                        done_any = true;
                        break 'outer;
                    }
                    if partners.contains(&b1) {
                        // Jackpot: b1 should not be a partner of this.
                        Self::remove_partner(parts, this, upper, b1);
                        Self::remove_partner(parts, b1, !upper, this);
                        done_any = true;
                        break 'outer;
                    }
                }
            }
            if !done_any {
                return;
            }
        }
    }

    /// `ColPartition::RefinePartnersByType` (colpartition.cpp:2010): keep only the
    /// partners whose type is similar. A partition that is not image, line or
    /// table keeps only partners of the same type; an image-ish partition may only
    /// partner another polyimage. Both sides of every rejected link are removed.
    pub fn refine_partners_by_type(parts: &mut [ColPartition], this: usize, upper: bool) {
        let list = if upper {
            parts[this].upper_partners.clone()
        } else {
            parts[this].lower_partners.clone()
        };
        let is_image = parts[this].is_image_type();
        let is_line = parts[this].blob_type().is_line();
        let is_table = parts[this].box_type() == PolyBlockType::Table;
        for partner in list {
            let keep = if !is_image && !is_line && !is_table {
                // Keep only partners matching this partition's type.
                Self::types_similar(parts[this].box_type(), parts[partner].box_type())
            } else {
                // Only polyimages are allowed to have partners of any kind.
                parts[partner].blob_type() == BlobRegionType::PolyImage
                    && parts[this].blob_type() == BlobRegionType::PolyImage
            };
            if !keep {
                Self::remove_partner(parts, partner, !upper, this);
                Self::remove_partner(parts, this, upper, partner);
            }
        }
    }

    /// `ColPartition::SmoothPartnerRun` (colpartition.cpp:1884): take the largest
    /// region type over the run of lower partners and give it to every partition
    /// in the run. The C++ leaves the column assignment disabled behind its
    /// TODO, so `working_set_count` is only kept for the signature.
    pub fn smooth_partner_run(parts: &mut [ColPartition], idx: usize, working_set_count: i32) {
        let mut max_type = parts[idx].box_type();
        let mut next = parts[idx].singleton_partner(false);
        while let Some(p) = next {
            if parts[p].box_type() > max_type {
                max_type = parts[p].box_type();
            }
            next = parts[p].singleton_partner(false);
        }
        parts[idx].set_type(max_type);
        let mut next = parts[idx].singleton_partner(false);
        while let Some(p) = next {
            parts[p].set_type(max_type);
            next = parts[p].singleton_partner(false);
        }
        let _ = working_set_count;
    }

    /// `ColPartition::AddPartner` (colpartition.cpp:638): link the two partitions
    /// vertically, keeping both partner lists in box-left order and free of
    /// duplicates. `upper` says the partner lies above `this`.
    pub fn add_partner(parts: &mut [ColPartition], this: usize, partner: usize, upper: bool) {
        if upper {
            Self::add_sorted_by_box_left(parts, partner, this, true);
            Self::add_sorted_by_box_left(parts, this, partner, false);
        } else {
            Self::add_sorted_by_box_left(parts, partner, this, false);
            Self::add_sorted_by_box_left(parts, this, partner, true);
        }
    }

    /// The `add_sorted(SortByBoxLeft, unique=true, …)` the partner lists use:
    /// insert `idx` into `parts[host]`'s lower (or upper) partner list, keeping
    /// box-left order and uniqueness. The keys are snapshotted before the list
    /// is written, since a list entry names another partition.
    fn add_sorted_by_box_left(parts: &mut [ColPartition], host: usize, idx: usize, to_lower: bool) {
        let left = parts[idx].bbox.left;
        let mut keys: Vec<(i32, usize)> = {
            let list = if to_lower {
                &parts[host].lower_partners
            } else {
                &parts[host].upper_partners
            };
            list.iter().map(|&o| (parts[o].bbox.left, o)).collect()
        };
        if keys.iter().any(|&(_, o)| o == idx) {
            return;
        }
        let pos = keys.partition_point(|&(k, _)| k <= left);
        keys.insert(pos, (left, idx));
        let new_list: Vec<usize> = keys.into_iter().map(|(_, o)| o).collect();
        if to_lower {
            parts[host].lower_partners = new_list;
        } else {
            parts[host].upper_partners = new_list;
        }
    }

    /// `ColPartition::FakePartition` (colpartition.cpp:108): a partition standing
    /// for a box with no blobs behind it — the image parts the image pass
    /// builds are these. The C++ gives it a fake blob; the port's partitions
    /// carry their box directly, so the partition holds no blob indices.
    pub fn fake_partition(
        boxed: GridBox,
        block_type: PolyBlockType,
        blob_type: BlobRegionType,
        flow: BlobTextFlowType,
    ) -> ColPartition {
        let mut part = ColPartition::new(blob_type, (0, 1));
        part.set_type(block_type);
        part.flow = flow;
        part.bbox = boxed;
        part.set_left_margin(boxed.left);
        part.set_right_margin(boxed.right);
        // The C++'s ComputeLimits over its single fake blob.
        part.median_top = boxed.top;
        part.median_bottom = boxed.bottom;
        part.median_left = boxed.left;
        part.median_right = boxed.right;
        part.median_width = boxed.width();
        part.median_height = boxed.height();
        part
    }

    /// `ColPartition::SortByBBox` (colpartition.h:710): partitions whose y middles
    /// fall inside each other sort by increasing x, the rest by decreasing y.
    pub fn sort_by_bbox(a: &ColPartition, b: &ColPartition) -> std::cmp::Ordering {
        let mid_y1 = (a.bbox.bottom + a.bbox.top) / 2;
        let mid_y2 = (b.bbox.bottom + b.bbox.top) / 2;
        if (b.bbox.bottom <= mid_y1 && mid_y1 <= b.bbox.top)
            || (a.bbox.bottom <= mid_y2 && mid_y2 <= a.bbox.top)
        {
            // Sort by increasing x.
            ((a.bbox.left + a.bbox.right) / 2).cmp(&((b.bbox.left + b.bbox.right) / 2))
        } else {
            // Sort by decreasing y.
            mid_y2.cmp(&mid_y1)
        }
    }

    /// `ClipCoord` (colpartition.cpp:1602): clamp a point into the page bounds.
    pub fn clip_coord(bleft: (i32, i32), tright: (i32, i32), pos: (i32, i32)) -> (i32, i32) {
        (
            pos.0.clamp(bleft.0, tright.0),
            pos.1.clamp(bleft.1, tright.1),
        )
    }

    /// `UpdateLeftMargin` (colpartition.cpp:2504): intersect the left margin of
    /// the run so far with this partition's, returning false when they are
    /// disjoint (which ends the run).
    pub fn update_left_margin(
        part: &ColPartition,
        margin_left: &mut i32,
        margin_right: &mut i32,
    ) -> bool {
        let part_box = part.bbox;
        let (top, bottom) = (part_box.top, part_box.bottom);
        let tl_key = part.sort_key(part.left_margin, top);
        let tr_key = part.sort_key(part_box.left, top);
        let bl_key = part.sort_key(part.left_margin, bottom);
        let br_key = part.sort_key(part_box.left, bottom);
        let left_key = tl_key.max(bl_key);
        let right_key = tr_key.min(br_key);
        if left_key <= *margin_right && right_key >= *margin_left {
            // This part is good, so keep it.
            *margin_right = (*margin_right).min(right_key);
            *margin_left = (*margin_left).max(left_key);
            return true;
        }
        false
    }

    /// `UpdateRightMargin` (colpartition.cpp:2593): the mirror image at the
    /// right margin.
    pub fn update_right_margin(
        part: &ColPartition,
        margin_left: &mut i32,
        margin_right: &mut i32,
    ) -> bool {
        let part_box = part.bbox;
        let (top, bottom) = (part_box.top, part_box.bottom);
        let tl_key = part.sort_key(part_box.right, top);
        let tr_key = part.sort_key(part.right_margin, top);
        let bl_key = part.sort_key(part_box.right, bottom);
        let br_key = part.sort_key(part.right_margin, bottom);
        let left_key = tl_key.max(bl_key);
        let right_key = tr_key.min(br_key);
        if left_key <= *margin_right && right_key >= *margin_left {
            *margin_right = (*margin_right).min(right_key);
            *margin_left = (*margin_left).max(left_key);
            return true;
        }
        false
    }

    /// `ColPartition::LeftEdgeRun` (colpartition.cpp:2529): the left edge
    /// segment of the run of partitions whose left margins intersect, starting
    /// at `cursor` and leaving the cursor at the start of the next run.
    pub fn left_edge_run(parts: &[ColPartition], cursor: &mut usize) -> ((i32, i32), (i32, i32)) {
        let n = parts.len();
        let start_part = *cursor;
        let mut start_y = parts[*cursor].bbox.top;
        if *cursor != 0 {
            let prev_bottom = parts[*cursor - 1].bbox.bottom;
            if prev_bottom < start_y {
                start_y = prev_bottom;
            } else if prev_bottom > start_y {
                start_y = (start_y + prev_bottom) / 2;
            }
        }
        let (mut margin_left, mut margin_right) = (-i32::MAX, i32::MAX);
        Self::update_left_margin(&parts[*cursor], &mut margin_left, &mut margin_right);
        loop {
            *cursor = (*cursor + 1) % n;
            if *cursor == 0 {
                break;
            }
            if !Self::update_left_margin(&parts[*cursor], &mut margin_left, &mut margin_right) {
                break;
            }
        }
        // The run ended. If we were pushed inwards, compute the next run and
        // extend it backwards to find the tight end of this run.
        let (mut next_margin_left, mut next_margin_right) = (-i32::MAX, i32::MAX);
        Self::update_left_margin(
            &parts[*cursor],
            &mut next_margin_left,
            &mut next_margin_right,
        );
        if next_margin_left > margin_right {
            let mut next = *cursor;
            loop {
                next = (next + 1) % n;
                if next == 0
                    || !Self::update_left_margin(
                        &parts[next],
                        &mut next_margin_left,
                        &mut next_margin_right,
                    )
                {
                    break;
                }
            }
            while *cursor != start_part {
                *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                if !Self::update_left_margin(
                    &parts[*cursor],
                    &mut next_margin_left,
                    &mut next_margin_right,
                ) {
                    break;
                }
            }
            *cursor = (*cursor + 1) % n;
        }
        // Now the end_y.
        let prev = if *cursor == 0 { n - 1 } else { *cursor - 1 };
        let mut end_y = parts[prev].bbox.bottom;
        if *cursor != 0 && parts[*cursor].bbox.top < end_y {
            end_y = (end_y + parts[*cursor].bbox.top) / 2;
        }
        let start = (parts[prev].x_at_y(margin_right, start_y), start_y);
        let end = (parts[prev].x_at_y(margin_right, end_y), end_y);
        (start, end)
    }

    /// `ColPartition::RightEdgeRun` (colpartition.cpp:2619): the mirror image of
    /// the left edge run at the right margin, iterating backwards.
    pub fn right_edge_run(parts: &[ColPartition], cursor: &mut usize) -> ((i32, i32), (i32, i32)) {
        let n = parts.len();
        let start_part = *cursor;
        let mut start_y = parts[*cursor].bbox.bottom;
        if *cursor + 1 < n {
            let next_y = parts[*cursor + 1].bbox.top;
            if next_y > start_y {
                start_y = next_y;
            } else if next_y < start_y {
                start_y = (start_y + next_y) / 2;
            }
        }
        let (mut margin_left, mut margin_right) = (-i32::MAX, i32::MAX);
        Self::update_right_margin(&parts[*cursor], &mut margin_left, &mut margin_right);
        loop {
            *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
            if *cursor + 1 == n {
                break;
            }
            if !Self::update_right_margin(&parts[*cursor], &mut margin_left, &mut margin_right) {
                break;
            }
        }
        // The run ended. If we were pushed inwards, extend the next run forwards
        // to find the tight end of this one.
        let (mut next_margin_left, mut next_margin_right) = (-i32::MAX, i32::MAX);
        Self::update_right_margin(
            &parts[*cursor],
            &mut next_margin_left,
            &mut next_margin_right,
        );
        if next_margin_right < margin_left {
            let mut next = *cursor;
            loop {
                next = if next == 0 { n - 1 } else { next - 1 };
                if next + 1 == n
                    || !Self::update_right_margin(
                        &parts[next],
                        &mut next_margin_left,
                        &mut next_margin_right,
                    )
                {
                    break;
                }
            }
            while *cursor != start_part {
                *cursor = (*cursor + 1) % n;
                if !Self::update_right_margin(
                    &parts[*cursor],
                    &mut next_margin_left,
                    &mut next_margin_right,
                ) {
                    break;
                }
            }
            *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
        }
        // Now the end_y.
        let next = (*cursor + 1) % n;
        let mut end_y = parts[next].bbox.top;
        if *cursor + 1 != n && parts[*cursor].bbox.bottom > end_y {
            end_y = (end_y + parts[*cursor].bbox.bottom) / 2;
        }
        let start = (parts[next].x_at_y(margin_left, start_y), start_y);
        let end = (parts[next].x_at_y(margin_left, end_y), end_y);
        (start, end)
    }

    /// `MoveBlobsToBlock` (colpartition.cpp:1621): build the matching TO_BLOCK,
    /// move every blob of the parts into it and record the parts as used. The
    /// median blob size — the width for vertical text — becomes the line size,
    /// and the block's height (or width) bounds the spacing.
    pub fn move_blobs_to_block(
        vertical_text: bool,
        line_spacing: i32,
        block: crate::textord::workingpartset::Block,
        block_parts: &[usize],
        parts: &[ColPartition],
        blobs: &[PartBlob],
        used_parts: &mut Vec<usize>,
    ) -> Option<crate::textord::workingpartset::ToBlock> {
        let block_box = block.bbox;
        let mut sizes = Stats::new(0, block_box.width().max(block_box.height()).max(1) - 1);
        let text_type = !block.block_type.is_image_type()
            && !block.block_type.is_line_type()
            && block.block_type != PolyBlockType::Noise;
        let mut to_block = crate::textord::workingpartset::ToBlock {
            block: block.clone(),
            ..Default::default()
        };
        for &part_idx in block_parts {
            let part = &parts[part_idx];
            // Transfer the blobs of every region to the output block.
            for &b in &part.boxes {
                if vertical_text {
                    sizes.add(blobs[b].bbox.width(), 1);
                } else {
                    sizes.add(blobs[b].bbox.height(), 1);
                }
                to_block.blobs.push(b);
            }
            used_parts.push(part_idx);
        }
        if text_type && to_block.blobs.is_empty() {
            return None;
        }
        to_block.line_size = sizes.median() as f32;
        let (dim, bound) = if vertical_text {
            (block_box.width(), block_box.width())
        } else {
            (block_box.height(), block_box.height())
        };
        let spacing = if bound < line_spacing {
            bound
        } else {
            line_spacing
        };
        to_block.line_spacing = spacing as f32;
        to_block.max_blob_size = (dim + 1) as f32;
        Some(to_block)
    }

    /// `ColPartition::MakeVerticalTextBlock` (colpartition.cpp:1757): the
    /// vertical-text case, which is a plain rectangle over the parts.
    pub fn make_vertical_text_block(
        block_parts: &[usize],
        parts: &[ColPartition],
        blobs: &[PartBlob],
        used_parts: &mut Vec<usize>,
    ) -> Option<crate::textord::workingpartset::ToBlock> {
        if block_parts.is_empty() {
            return None;
        }
        let first = &parts[block_parts[0]];
        let mut block_box = first.bbox;
        let line_spacing = block_box.width();
        let block_type = first.box_type();
        for &p in block_parts {
            block_box = block_box.union(&parts[p].bbox);
        }
        let block = crate::textord::workingpartset::Block {
            bbox: block_box,
            block_type,
            ..Default::default()
        };
        Self::move_blobs_to_block(
            true,
            line_spacing,
            block,
            block_parts,
            parts,
            blobs,
            used_parts,
        )
    }

    /// `ColPartition::MakeBlock` (colpartition.cpp:1697): turn a list of
    /// partitions — sorted into reading order first, so the polygon and the
    /// bounding box are valid — into a BLOCK with its edge-run polygon and the
    /// matching TO_BLOCK.
    pub fn make_block(
        bleft: (i32, i32),
        tright: (i32, i32),
        block_parts: &mut [usize],
        parts: &[ColPartition],
        blobs: &[PartBlob],
        used_parts: &mut Vec<usize>,
    ) -> Option<crate::textord::workingpartset::ToBlock> {
        if block_parts.is_empty() {
            return None;
        }
        // If the parts are not in reading order the polygon would be invalid.
        block_parts.sort_by(|&a, &b| Self::sort_by_bbox(&parts[a], &parts[b]));
        let first = &parts[block_parts[0]];
        let block_type = first.box_type();
        if block_type == PolyBlockType::VerticalText {
            return Self::make_vertical_text_block(block_parts, parts, blobs, used_parts);
        }
        // LineSpacingBlocks has handed us evenly spaced lines, so the spacing
        // comes from the first partition.
        let mut line_spacing = first.bottom_spacing;
        if line_spacing < first.median_height {
            line_spacing = first.bbox.height();
        }
        // Walk the left edge, then the right edge, collecting the polygon.
        let ordered: Vec<ColPartition> = block_parts.iter().map(|&i| parts[i].clone()).collect();
        let mut vertices: Vec<(i32, i32)> = Vec::new();
        let (mut min_x, mut max_x) = (i32::MAX, -i32::MAX);
        let (mut min_y, mut max_y) = (i32::MAX, -i32::MAX);
        let n = ordered.len();
        let mut cursor = 0usize;
        let mut iteration = 0;
        loop {
            let (start, end) = if iteration == 0 {
                Self::left_edge_run(&ordered, &mut cursor)
            } else {
                Self::right_edge_run(&ordered, &mut cursor)
            };
            let start = Self::clip_coord(bleft, tright, start);
            let end = Self::clip_coord(bleft, tright, end);
            vertices.push(start);
            vertices.push(end);
            for (x, y) in [start, end] {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
            if (iteration == 0 && cursor == 0) || (iteration == 1 && cursor + 1 == n) {
                iteration += 1;
                if iteration >= 2 {
                    break;
                }
            }
        }
        let block = crate::textord::workingpartset::Block {
            bbox: GridBox {
                left: min_x,
                bottom: min_y,
                right: max_x,
                top: max_y,
            },
            poly: vertices,
            block_type,
            ..Default::default()
        };
        Self::move_blobs_to_block(
            false,
            line_spacing,
            block,
            block_parts,
            parts,
            blobs,
            used_parts,
        )
    }

    /// `ColPartition::BottomSpacingMargin` (colpartition.cpp:2483): the drift a
    /// bottom spacing may have, plus the line's own side step.
    pub fn bottom_spacing_margin(&self, resolution: i32) -> i32 {
        // colpartition.cpp:53.
        const K_MAX_SPACING_DRIFT: f64 = 1.0 / 72.0;
        (K_MAX_SPACING_DRIFT * f64::from(resolution) + 0.5) as i32 + self.side_step
    }

    /// `ColPartition::TopSpacingMargin` (colpartition.cpp:2489): a fraction of
    /// the median height on top of the bottom margin.
    pub fn top_spacing_margin(&self, resolution: i32) -> i32 {
        // colpartition.cpp:56.
        const K_MAX_TOP_SPACING_FRACTION: f64 = 0.25;
        (K_MAX_TOP_SPACING_FRACTION * f64::from(self.median_height) + 0.5) as i32
            + self.bottom_spacing_margin(resolution)
    }

    /// `ColPartition::SpacingEqual` (colpartition.cpp:2443): both the top and
    /// the bottom spacing are within the margins of the given spacing.
    pub fn spacing_equal(&self, spacing: i32, resolution: i32) -> bool {
        let bottom_error = self.bottom_spacing_margin(resolution);
        let top_error = self.top_spacing_margin(resolution);
        (self.bottom_spacing - spacing).abs() <= bottom_error
            && (self.top_spacing - spacing).abs() <= top_error
    }

    /// `ColPartition::SpacingsEqual` (colpartition.cpp:2452): this and the
    /// other partition agree on their spacings within the margins.
    pub fn spacings_equal(&self, other: &ColPartition, resolution: i32) -> bool {
        let bottom_error = self
            .bottom_spacing_margin(resolution)
            .max(other.bottom_spacing_margin(resolution));
        let top_error = self
            .top_spacing_margin(resolution)
            .max(other.top_spacing_margin(resolution));
        (self.bottom_spacing - other.bottom_spacing).abs() <= bottom_error
            && ((self.top_spacing - other.top_spacing).abs() <= top_error
                || (self.top_spacing + other.top_spacing - self.bottom_spacing * 2).abs()
                    <= bottom_error)
    }

    /// `ColPartition::SummedSpacingOK` (colpartition.cpp:2467): the summed top
    /// and bottom spacings match the given spacing, or twice it.
    pub fn summed_spacing_ok(&self, other: &ColPartition, spacing: i32, resolution: i32) -> bool {
        let bottom_error = self
            .bottom_spacing_margin(resolution)
            .max(other.bottom_spacing_margin(resolution));
        let top_error = self
            .top_spacing_margin(resolution)
            .max(other.top_spacing_margin(resolution));
        let bottom_total = self.bottom_spacing + other.bottom_spacing;
        let top_total = self.top_spacing + other.top_spacing;
        ((spacing - bottom_total).abs() <= bottom_error && (spacing - top_total).abs() <= top_error)
            || ((spacing * 2 - bottom_total).abs() <= bottom_error
                && (spacing * 2 - top_total).abs() <= top_error)
    }

    /// `ColPartition::SizesSimilar` (colpartition.cpp:2496): the median heights
    /// agree within the size ratio.
    pub fn sizes_similar(&self, other: &ColPartition) -> bool {
        // colpartition.cpp:61.
        const K_MAX_SIZE_RATIO: f64 = 1.5;
        f64::from(self.median_height) <= f64::from(other.median_height) * K_MAX_SIZE_RATIO
            && f64::from(other.median_height) <= f64::from(self.median_height) * K_MAX_SIZE_RATIO
    }

    /// `SpacingNeighbourhood` (colpartition.cpp:42) — the entries of a
    /// neighbourhood of lines that `smooth_spacings` keeps for blip detection.
    pub const PN_ABOVE2: usize = 0;
    pub const PN_ABOVE1: usize = 1;
    pub const PN_UPPER: usize = 2;
    pub const PN_LOWER: usize = 3;
    pub const PN_BELOW1: usize = 4;
    pub const PN_BELOW2: usize = 5;
    pub const PN_COUNT: usize = 6;

    /// `MedianSpacing` (colpartition.cpp:2250): the median of the top and bottom
    /// spacings of the list from `start` onwards.
    pub fn median_spacing(parts: &[ColPartition], page_height: i32, start: usize) -> i32 {
        let mut stats = Stats::new(0, page_height - 1);
        for p in parts.iter().skip(start) {
            stats.add(p.bottom_spacing, 1);
            stats.add(p.top_spacing, 1);
        }
        (stats.median() + 0.5) as i32
    }

    /// `OKSpacingBlip` (colpartition.cpp:2428): a blip in the spacings is fine when
    /// the upper and lower lines sum to an acceptable spacing and one of their
    /// outer neighbours is spaced as the median.
    pub fn ok_spacing_blip(
        resolution: i32,
        median_space: i32,
        neighbourhood: &[Option<usize>; Self::PN_COUNT],
        parts: &[ColPartition],
        offset: i32,
    ) -> bool {
        let get = |i: i32| -> Option<usize> {
            let idx = i + offset;
            if idx < 0 {
                None
            } else {
                neighbourhood.get(idx as usize).copied().flatten()
            }
        };
        let (Some(upper), Some(lower)) = (get(Self::PN_UPPER as i32), get(Self::PN_LOWER as i32))
        else {
            return false;
        };
        if !parts[upper].summed_spacing_ok(&parts[lower], median_space, resolution) {
            return false;
        }
        if let Some(above1) = get(Self::PN_ABOVE1 as i32) {
            if parts[above1].spacing_equal(median_space, resolution) {
                return true;
            }
        }
        if let Some(below1) = get(Self::PN_BELOW1 as i32) {
            if parts[below1].spacing_equal(median_space, resolution) {
                return true;
            }
        }
        false
    }

    /// `ColPartition::SmoothSpacings` (colpartition.cpp:2279): group the spacings
    /// of a list of lines so that occasional offsets caused by anomalous text —
    /// all caps, descenders, joined words — do not split a block, and set the mean
    /// spacing on each group.
    pub fn smooth_spacings(parts: &mut [ColPartition], resolution: i32, page_height: i32) {
        let n = parts.len();
        if n == 0 {
            return;
        }
        let mut neighbourhood: [Option<usize>; Self::PN_COUNT] = [None; Self::PN_COUNT];
        let mut median_space = Self::median_spacing(parts, page_height, 0);
        let mut start_it = 0usize;
        let mut end_it = 0usize;
        let mut it = 0usize;
        for (i, slot) in neighbourhood.iter_mut().enumerate() {
            if i < Self::PN_UPPER || it >= n {
                *slot = None;
            } else {
                if i == Self::PN_LOWER {
                    end_it = it;
                }
                *slot = Some(it);
                it += 1;
            }
        }
        while let Some(upper) = neighbourhood[Self::PN_UPPER] {
            let lower = neighbourhood[Self::PN_LOWER];
            let group_ended = match lower {
                None => true,
                Some(lower) => {
                    !parts[upper].spacings_equal(&parts[lower], resolution)
                        && !Self::ok_spacing_blip(
                            resolution,
                            median_space,
                            &neighbourhood,
                            parts,
                            0,
                        )
                        && (neighbourhood[Self::PN_UPPER - 1].is_none()
                            || neighbourhood[Self::PN_LOWER - 1].is_none()
                            || !Self::ok_spacing_blip(
                                resolution,
                                median_space,
                                &neighbourhood,
                                parts,
                                -1,
                            )
                            || !parts[lower].spacing_equal(median_space, resolution))
                        && (neighbourhood[Self::PN_UPPER + 1].is_none()
                            || neighbourhood[Self::PN_LOWER + 1].is_none()
                            || !Self::ok_spacing_blip(
                                resolution,
                                median_space,
                                &neighbourhood,
                                parts,
                                1,
                            )
                            || !parts[upper].spacing_equal(median_space, resolution))
                }
            };
            if group_ended {
                // Compute the mean spacing over the group, leaving the last line
                // out since its spacing is what ended the group.
                let last_part = upper;
                let mut total_bottom = 0.0;
                let mut total_top = 0.0;
                let mut total_count = 0;
                let mut cursor = start_it;
                while cursor != last_part && cursor < n {
                    total_bottom += f64::from(parts[cursor].bottom_spacing);
                    total_top += f64::from(parts[cursor].top_spacing);
                    total_count += 1;
                    cursor += 1;
                }
                if total_count > 0 {
                    let top_spacing = (total_top / f64::from(total_count) + 0.5) as i32;
                    let bottom_spacing = (total_bottom / f64::from(total_count) + 0.5) as i32;
                    let mut cursor = start_it;
                    while cursor != last_part && cursor < n {
                        parts[cursor].top_spacing = top_spacing;
                        parts[cursor].bottom_spacing = bottom_spacing;
                        cursor += 1;
                    }
                }
                // The lower line starts the next group.
                start_it = end_it;
                median_space = Self::median_spacing(parts, page_height, end_it);
            }
            // Shuffle the neighbourhood window forward.
            for j in 1..Self::PN_COUNT {
                neighbourhood[j - 1] = neighbourhood[j];
            }
            if it >= n {
                neighbourhood[Self::PN_COUNT - 1] = None;
            } else {
                neighbourhood[Self::PN_COUNT - 1] = Some(it);
                it += 1;
            }
            end_it += 1;
        }
    }

    /// `ColPartition::LineSpacingBlocks` (colpartition.cpp:1473): compute each
    /// line's side step and top/bottom spacings, smooth them into equal-spacing
    /// groups, then make one block per group. The created blocks are returned,
    /// and the partitions that were used go to `used_parts`.
    #[allow(clippy::too_many_arguments)]
    pub fn line_spacing_blocks(
        bleft: (i32, i32),
        tright: (i32, i32),
        resolution: i32,
        block_parts: &[usize],
        parts: &mut [ColPartition],
        blobs: &[PartBlob],
        used_parts: &mut Vec<usize>,
    ) -> (
        Vec<crate::textord::workingpartset::Block>,
        Vec<crate::textord::workingpartset::ToBlock>,
    ) {
        // colpartition.cpp:59.
        const K_MAX_SAME_BLOCK_LINE_SPACING: i32 = 3;
        let page_height = tright.1 - bleft.1;
        let part_count = block_parts.len();
        let mut max_line_height = 0;
        // Compute the initial spacing stats.
        for (i, &p) in block_parts.iter().enumerate() {
            let height = parts[p].bbox.height();
            max_line_height = max_line_height.max(height);
            let mut side_steps = Stats::new(0, height.max(1) - 1);
            let boxes = parts[p].boxes.clone();
            if !boxes.is_empty() {
                let mut prev_bottom = blobs[boxes[0]].bbox.bottom;
                for &b in boxes.iter().skip(1) {
                    let bottom = blobs[b].bbox.bottom;
                    side_steps.add((bottom - prev_bottom).abs(), 1);
                    prev_bottom = bottom;
                }
            }
            parts[p].side_step = (side_steps.median() + 0.5) as i32;
            if i + 1 < part_count {
                let next = block_parts[i + 1];
                parts[p].bottom_spacing = parts[p].median_bottom - parts[next].median_bottom;
                parts[p].top_spacing = parts[p].median_top - parts[next].median_top;
            } else {
                parts[p].bottom_spacing = page_height;
                parts[p].top_spacing = page_height;
            }
        }
        if part_count == 0 {
            return (Vec::new(), Vec::new());
        }
        // Smooth the spacings, then write the results back.
        let mut ordered: Vec<ColPartition> =
            block_parts.iter().map(|&p| parts[p].clone()).collect();
        Self::smooth_spacings(&mut ordered, resolution, page_height);
        for (i, &p) in block_parts.iter().enumerate() {
            parts[p].top_spacing = ordered[i].top_spacing;
            parts[p].bottom_spacing = ordered[i].bottom_spacing;
        }
        let mut blocks: Vec<crate::textord::workingpartset::Block> = Vec::new();
        let mut to_blocks: Vec<crate::textord::workingpartset::ToBlock> = Vec::new();
        let same_block_threshold = max_line_height * K_MAX_SAME_BLOCK_LINE_SPACING;
        let mut spacing_parts: Vec<usize> = Vec::new();
        let mut i = 0usize;
        while i < part_count {
            let part = block_parts[i];
            spacing_parts.push(part);
            i += 1;
            let mut boundary = i >= part_count
                || parts[part].bottom_spacing > same_block_threshold
                || !parts[part].spacings_equal(&parts[block_parts[i]], resolution);
            if boundary && i < part_count && parts[part].bottom_spacing <= same_block_threshold {
                // A spacing boundary: check whether the next line belongs
                // better in the current block or the next one.
                let next_part = block_parts[i];
                let third_part = if i + 1 < part_count {
                    Some(block_parts[i + 1])
                } else {
                    None
                };
                if parts[part].sizes_similar(&parts[next_part])
                    && parts[next_part].median_height * K_MAX_SAME_BLOCK_LINE_SPACING
                        > parts[part].bottom_spacing
                    && parts[part].median_height * K_MAX_SAME_BLOCK_LINE_SPACING
                        > parts[part].top_spacing
                {
                    let add_to_current = match third_part {
                        // `third_part == nullptr` (colpartition.cpp:1568) opens
                        // the condition outright.
                        None => true,
                        Some(t) => {
                            !parts[next_part].sizes_similar(&parts[t])
                                || parts[t].median_height * K_MAX_SAME_BLOCK_LINE_SPACING
                                    <= parts[next_part].bottom_spacing
                                || parts[next_part].median_height * K_MAX_SAME_BLOCK_LINE_SPACING
                                    <= parts[next_part].top_spacing
                                || parts[next_part].bottom_spacing > parts[part].bottom_spacing
                        }
                    };
                    if add_to_current {
                        spacing_parts.push(next_part);
                        i += 1;
                        boundary = true;
                    }
                }
            }
            if boundary {
                let to_block =
                    Self::make_block(bleft, tright, &mut spacing_parts, parts, blobs, used_parts);
                if let Some(to_block) = to_block {
                    blocks.push(to_block.block.clone());
                    to_blocks.push(to_block);
                }
                spacing_parts.clear();
            }
        }
        (blocks, to_blocks)
    }

    /// `ColPartition::IsPulloutType` (colpartition.cpp): pullout text or image.
    pub fn is_pullout_type(&self) -> bool {
        matches!(
            self.box_type(),
            PolyBlockType::PulloutText | PolyBlockType::PulloutImage
        )
    }

    /// `ColPartition::IsSingleton`: one blob only.
    pub fn is_singleton(&self) -> bool {
        self.boxes.len() == 1
    }

    /// `ColPartition::HOverlaps`: the bounding boxes overlap horizontally.
    pub fn h_overlaps(&self, other: &ColPartition) -> bool {
        self.bbox.x_overlap(&other.bbox)
    }

    /// `ColPartition::VOverlaps`: the bounding boxes overlap vertically
    /// (a negative y gap).
    pub fn v_overlaps(&self, other: &ColPartition) -> bool {
        self.bbox.y_gap(&other.bbox) < 0
    }

    /// `ColPartition::VCoreOverlap`: the vertical overlap by median. Only
    /// meaningful on horizontal partitions.
    pub fn v_core_overlap(&self, other: &ColPartition) -> i32 {
        if self.median_bottom == i32::MAX || other.median_bottom == i32::MAX {
            return 0;
        }
        self.median_top.min(other.median_top) - self.median_bottom.max(other.median_bottom)
    }

    /// `ColPartition::HCoreOverlap`: the horizontal overlap by median. Only
    /// meaningful on vertical partitions.
    pub fn h_core_overlap(&self, other: &ColPartition) -> i32 {
        self.median_right.min(other.median_right) - self.median_left.max(other.median_left)
    }

    /// `ColPartition::XAtY(sort_key, y)` — the x of a key line at height y.
    pub fn x_at_y(&self, sort_key: i32, y: i32) -> i32 {
        crate::textord::tabvector::TabVector::x_at_y_for(self.vertical, sort_key, y)
    }

    /// `ColPartition::LeftAtY`: the left edge at height y, from the sort key.
    pub fn left_at_y(&self, y: i32) -> i32 {
        self.x_at_y(self.left_key, y)
    }

    /// `ColPartition::RightAtY`: the right edge at height y.
    pub fn right_at_y(&self, y: i32) -> i32 {
        self.x_at_y(self.right_key, y)
    }

    /// `ColPartition::ColumnContains`: the column at height y covers x
    /// (with the C++'s one-pixel slack).
    pub fn column_contains(&self, x: i32, y: i32) -> bool {
        self.left_at_y(y) - 1 <= x && x <= self.right_at_y(y) + 1
    }

    /// `ColPartition::MidY`.
    pub fn mid_y(&self) -> i32 {
        (self.bbox.top + self.bbox.bottom) / 2
    }

    /// `ColPartition::SplitAt` (colpartition.cpp:865): split at the given x,
    /// keeping the left half here and returning the right half. Returns None
    /// when the split would move nothing or everything.
    pub fn split_at(&mut self, split_x: i32, blobs: &[PartBlob]) -> Option<ColPartition> {
        if split_x <= self.bbox.left || split_x >= self.bbox.right {
            return None; // There will be no change.
        }
        let mut keep: Vec<usize> = Vec::new();
        let mut moved: Vec<usize> = Vec::new();
        for &bi in self.boxes.iter() {
            if blobs[bi].bbox.left >= split_x {
                moved.push(bi);
            } else {
                keep.push(bi);
            }
        }
        if keep.is_empty() || moved.is_empty() {
            // The C++ rejects an empty right half and puts the boxes back
            // when the left half would be empty, so both mean "no change".
            return None;
        }
        let mut split_part = self.shallow_copy();
        split_part.boxes = moved;
        self.boxes = keep;
        self.right_key_tab = false;
        split_part.left_key_tab = false;
        self.right_margin = split_x;
        split_part.left_margin = split_x;
        self.compute_limits(blobs);
        split_part.compute_limits(blobs);
        Some(split_part)
    }

    /// `ColPartition::ColumnRange` (colpartition.cpp): find the columns the
    /// partition spans and set the block type from the spanning. Returns the
    /// half-open (first_col, last_col) pair.
    pub fn column_range(
        &mut self,
        resolution: i32,
        columns: &crate::textord::colpartitionset::ColPartitionSet,
    ) -> (i32, i32) {
        let (span_type, first_col, last_col, _first_spanned) = columns.spanning_type(
            resolution,
            self.bbox.left,
            self.bbox.right,
            self.bbox.height().min(self.bbox.width()),
            self.mid_y(),
            self.left_margin,
            self.right_margin,
        );
        self.box_type = self.partition_type(span_type);
        (first_col, last_col)
    }

    /// `ColPartition::PartitionType` (colpartition.cpp:1056): the block type
    /// from the blob type and how the partition sits in the columns.
    pub fn partition_type(&self, flow: ColumnSpanningType) -> PolyBlockType {
        let mut flow = flow;
        if flow == ColumnSpanningType::Noise {
            if !matches!(
                self.blob_type,
                BlobRegionType::HLine
                    | BlobRegionType::VLine
                    | BlobRegionType::RectImage
                    | BlobRegionType::VertText
            ) {
                return PolyBlockType::Noise;
            }
            // Lines and images in the column gap still claim a place.
            flow = ColumnSpanningType::Flowing;
        }
        match self.blob_type {
            BlobRegionType::Noise => PolyBlockType::Noise,
            BlobRegionType::HLine => PolyBlockType::HorzLine,
            BlobRegionType::VLine => PolyBlockType::VertLine,
            BlobRegionType::RectImage | BlobRegionType::PolyImage => match flow {
                ColumnSpanningType::Flowing => PolyBlockType::FlowingImage,
                ColumnSpanningType::Heading => PolyBlockType::HeadingImage,
                ColumnSpanningType::Pullout => PolyBlockType::PulloutImage,
                ColumnSpanningType::Noise => unreachable!("noise flow was converted"),
            },
            BlobRegionType::VertText => PolyBlockType::VerticalText,
            BlobRegionType::Unknown | BlobRegionType::Text => match flow {
                ColumnSpanningType::Flowing => PolyBlockType::FlowingText,
                ColumnSpanningType::Heading => PolyBlockType::HeadingText,
                ColumnSpanningType::Pullout => PolyBlockType::PulloutText,
                ColumnSpanningType::Noise => unreachable!("noise flow was converted"),
            },
        }
    }

    /// `ColPartition::SetPartitionType` (colpartition.cpp:1024): resolve the
    /// column span from the column set and store the block type, forcing a
    /// pull-out that lies in unequal columns into the single column it
    /// actually spans.
    pub fn set_partition_type_from_columns(
        &mut self,
        resolution: i32,
        columns: &crate::textord::colpartitionset::ColPartitionSet,
    ) {
        let (span_type, mut first_column, mut last_column, first_spanned_col) = columns
            .spanning_type(
                resolution,
                self.bbox.left,
                self.bbox.right,
                self.bbox.height().min(self.bbox.width()),
                self.mid_y(),
                self.left_margin,
                self.right_margin,
            );
        if first_column < last_column
            && span_type == ColumnSpanningType::Pullout
            && !self.is_line_type()
        {
            // Unequal columns may mean the pull-out spans one of the columns
            // it lies in, so force it into just that column.
            if first_spanned_col >= 0 {
                first_column = first_spanned_col;
                last_column = first_spanned_col;
            } else if first_column & 1 == 0 {
                last_column = first_column;
            } else if last_column & 1 == 0 {
                first_column = last_column;
            } else {
                first_column = (first_column + last_column) / 2;
                last_column = first_column;
            }
        }
        self.first_column = first_column;
        self.last_column = last_column;
        self.box_type = self.partition_type(span_type);
    }

    /// `ColPartition::SetPartitionType` (colpartition.cpp:1024): resolve and
    /// store the type. The pull-out column allocation also in that function
    /// needs `ColPartitionSet`, which arrives with colfind's main loop.
    pub fn set_partition_type(&mut self, flow: ColumnSpanningType) {
        self.box_type = self.partition_type(flow);
    }

    /// `ColPartition::MakeToRow` (colpartition.cpp:1782): gather the partition's
    /// boxes into one text row, with the line size taken across the text
    /// direction — the median width for vertical text, the median height
    /// otherwise.
    ///
    /// The C++ hands the row each box's own TBOX top/bottom; the port's rows are
    /// in image coordinates, so the y is flipped back on the way in.
    pub fn make_to_row(
        &self,
        blobs: &[PartBlob],
        page_height: i32,
    ) -> Option<crate::textord::makerow::ToRow> {
        use crate::textord::makerow::{BlobBox, ToRow};
        let line_size = if self.is_vertical_type() {
            self.median_width
        } else {
            self.median_height
        } as f32;
        let mut row: Option<ToRow> = None;
        for &b in &self.boxes {
            let g = blobs[b].bbox;
            let top = page_height - g.top;
            let bottom = page_height - g.bottom;
            let boxed = BlobBox::new(g.left, top, g.width(), g.height());
            match row.as_mut() {
                None => {
                    row = Some(ToRow {
                        blobs: vec![boxed],
                        y_min: bottom as f32,
                        y_max: top as f32,
                        initial_y_min: bottom as f32,
                        ..Default::default()
                    });
                }
                Some(r) => {
                    r.blobs.push(boxed);
                    r.y_min = r.y_min.min(bottom as f32);
                    r.y_max = r.y_max.max(top as f32);
                }
            }
        }
        let _ = line_size;
        row
    }
}

/// `ColPartitionGrid::ExtractPartitionsAsBlocks` (colpartitiongrid.cpp:688):
/// the sparse-text way of turning partitions into blocks — every partition that
/// is vaguely like text becomes a block of its own, holding its boxes as a
/// single row. Partitions that are not text are dead and their boxes go with
/// them, and the grid is left empty.
pub fn extract_partitions_as_blocks(
    grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
    blobs: &[PartBlob],
    page_height: i32,
) -> (
    Vec<crate::textord::workingpartset::Block>,
    Vec<crate::textord::workingpartset::ToBlock>,
) {
    use crate::textord::workingpartset::{Block, ToBlock};
    let mut blocks: Vec<Block> = Vec::new();
    let mut to_blocks: Vec<ToBlock> = Vec::new();
    // The C++ walks the grid in its full-search order (bbgrid.h:685-715): the
    // rows from the top downwards and the columns left to right, and each blob
    // only at the cell its (left, bottom) corner falls in, however many cells
    // its box reaches. Within a cell the partitions keep their box-left order.
    let (gw, gh) = (grid.base.gridwidth, grid.base.gridheight);
    let mut by_cell: Vec<Vec<usize>> = vec![Vec::new(); (gw * gh).max(0) as usize];
    for idx in 0..grid.count_partitions() {
        let b = grid.partition(idx).bbox;
        let (gx, gy) = grid.base.grid_coords(b.left, b.bottom);
        // `NextFullSearch` (bbgrid.h:695) yields a box only at the cell its
        // (left, bottom) corner falls in, and only while the box is still
        // registered there — a partition that a merge absorbed is gone from
        // every cell, so the search never returns it. Walking the arena
        // instead re-emits those dead partitions, which turned one sparse
        // text line into several identical blocks.
        if !grid.cell(&gx, &gy).contains(&idx) {
            continue;
        }
        let ci = grid.base.cell_index(gx, gy);
        by_cell[ci].push(idx);
    }
    let mut order: Vec<usize> = Vec::new();
    for gy in (0..gh).rev() {
        for gx in 0..gw {
            let ci = grid.base.cell_index(gx, gy);
            let mut cell = std::mem::take(&mut by_cell[ci]);
            cell.sort_by_key(|&i| grid.partition(i).bbox.left);
            order.extend(cell);
        }
    }
    for idx in order {
        let part = grid.partition(idx).clone();
        let blob_type = part.blob_type();
        let is_text =
            blob_type.is_text() || (blob_type == BlobRegionType::Unknown && part.boxes.len() > 1);
        if !is_text {
            continue; // A dead partition: its boxes go with it.
        }
        let Some(row) = part.make_to_row(blobs, page_height) else {
            continue;
        };
        let vertical = blob_type == BlobRegionType::VertText;
        let bbox = part.bbox;
        let block = Block {
            bbox,
            block_type: if vertical {
                PolyBlockType::VerticalText
            } else {
                PolyBlockType::FlowingText
            },
            ..Default::default()
        };
        let mut to_block = ToBlock {
            block: block.clone(),
            blobs: part.boxes.clone(),
            rows: vec![row],
            ..Default::default()
        };
        // The page has not been differentially rotated here, so vertical text
        // measures itself across the other axis.
        if vertical {
            to_block.line_size = part.median_width as f32;
            to_block.line_spacing = bbox.width() as f32;
            to_block.max_blob_size = (bbox.width() + 1) as f32;
        } else {
            to_block.line_size = part.median_height as f32;
            to_block.line_spacing = bbox.height() as f32;
            to_block.max_blob_size = (bbox.height() + 1) as f32;
        }
        if to_block.line_size == 0.0 {
            to_block.line_size = 1.0;
        }
        blocks.push(block);
        to_blocks.push(to_block);
    }
    grid.clear_cells();
    (blocks, to_blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(left: i32, bottom: i32, right: i32, top: i32) -> PartBlob {
        PartBlob {
            bbox: GridBox {
                left,
                bottom,
                right,
                top,
            },
            ..Default::default()
        }
    }

    #[test]
    fn ctor_defaults_match_the_cpp() {
        let p = ColPartition::new(BlobRegionType::Text, (0, 1));
        assert_eq!(p.left_margin(), i32::MIN);
        assert_eq!(p.right_margin, i32::MAX);
        assert_eq!(p.median_bottom, i32::MAX);
        assert_eq!(p.median_top, i32::MIN);
        assert_eq!(p.median_left, i32::MAX);
        assert_eq!(p.median_right, i32::MIN);
        assert_eq!(p.blob_type(), BlobRegionType::Text);
    }

    #[test]
    fn compute_limits_unions_the_boxes_and_keys_the_edges() {
        let blobs = vec![blob(10, 20, 30, 40), blob(50, 25, 70, 45)];
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_type(PolyBlockType::FlowingText);
        p.add_box(&blobs, 0);
        p.add_box(&blobs, 1);
        p.compute_limits(&blobs);

        assert_eq!(
            p.bbox,
            GridBox {
                left: 10,
                bottom: 20,
                right: 70,
                top: 45
            }
        );
        // Horizontal text keys off the left/right edges.
        assert_eq!(p.left_key, 10);
        assert_eq!(p.right_key, 70);
        assert!(p.is_text_type() && !p.is_image_type() && !p.is_line_type());
    }

    #[test]
    fn text_medians_are_area_weighted() {
        // Two small boxes (area 400 and 400) plus one large (area 200*20=4000):
        // the large box dominates every median.
        let blobs = vec![
            blob(0, 0, 20, 20),
            blob(0, 100, 20, 120),
            blob(0, 200, 200, 220),
        ];
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_type(PolyBlockType::FlowingText);
        for i in 0..3 {
            p.add_box(&blobs, i);
        }
        p.compute_limits(&blobs);
        assert_eq!(p.median_top, 220, "weighted towards the wide box");
        assert_eq!(p.median_bottom, 200);
        // STATS::median lands one bucket past the hit and the C++ then
        // truncates `median() + 0.5`, so a constant 20 becomes 21.
        assert_eq!(p.median_height, 21);
        assert_eq!(p.median_right, 200);
    }

    #[test]
    fn image_partitions_take_the_bounding_box() {
        let blobs = vec![blob(0, 0, 20, 20), blob(60, 60, 100, 100)];
        let mut p = ColPartition::new(BlobRegionType::RectImage, (0, 1));
        p.set_type(PolyBlockType::FlowingImage);
        p.add_box(&blobs, 0);
        p.add_box(&blobs, 1);
        p.compute_limits(&blobs);
        assert!(p.is_image_type());
        assert_eq!(p.median_top, p.bbox.top);
        assert_eq!(p.median_bottom, p.bbox.bottom);
        assert_eq!(p.median_width, p.bbox.width());
        assert_eq!(p.median_height, p.bbox.height());
    }

    #[test]
    fn empty_partition_uses_the_margins() {
        let blobs: Vec<PartBlob> = Vec::new();
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_left_margin(5);
        p.set_right_margin(95);
        p.compute_limits(&blobs);
        assert_eq!(
            p.bbox,
            GridBox {
                left: 5,
                bottom: 0,
                right: 95,
                top: 0
            }
        );
        // No boxes → the medians stay at their sentinel values.
        assert_eq!(p.median_bottom, i32::MAX);
        assert_eq!(p.median_top, i32::MIN);
    }

    #[test]
    fn leader_blobs_are_ignored_by_the_medians_once_a_real_blob_exists() {
        let mut blobs = vec![
            blob(0, 0, 20, 40),     // real text
            blob(0, 300, 100, 302), // leader
        ];
        blobs[1].flow = BlobTextFlowType::Leader;
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_type(PolyBlockType::FlowingText);
        p.add_box(&blobs, 0);
        p.add_box(&blobs, 1);
        p.compute_limits(&blobs);
        // The union still covers the leader, but the medians do not.
        assert_eq!(p.bbox.top, 302);
        // Same `median()+0.5` truncation as above (40.5 → 41, 0.5 → 1).
        assert_eq!(p.median_top, 41);
        assert_eq!(p.median_bottom, 1);
    }

    #[test]
    fn vertical_text_keys_follow_the_sort_key_formula() {
        // BoxLeftKey/BoxRightKey are SortKey(box edge, MidY), so with the
        // vertical (1, 0) the key is the cross product x*0 - 1*y = -MidY for
        // both edges: the C++ keys collapse for this vertical direction.
        let blobs = vec![blob(10, 20, 30, 90)];
        let mut p = ColPartition::new(BlobRegionType::VertText, (1, 0));
        p.set_type(PolyBlockType::VerticalText);
        p.add_box(&blobs, 0);
        p.compute_limits(&blobs);
        assert!(p.is_vertical_type());
        assert_eq!(p.mid_y(), 55);
        assert_eq!(p.box_left_key(), -55);
        assert_eq!(p.box_right_key(), -55);
        assert_eq!(p.left_key, -55);
    }

    #[test]
    fn horizontal_keys_are_the_box_edges() {
        // With the usual page vertical (0, 1) the key is x, so the box edges
        // are the keys and the column width is the box width.
        let blobs = vec![blob(10, 0, 60, 40)];
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_type(PolyBlockType::FlowingText);
        p.add_box(&blobs, 0);
        p.compute_limits(&blobs);
        assert_eq!(p.box_left_key(), 10);
        assert_eq!(p.box_right_key(), 60);
        assert_eq!(p.column_width(), 50);
    }

    #[test]
    fn overlap_primitives_follow_the_cpp() {
        let mut a = ColPartition::new(BlobRegionType::Text, (0, 1));
        a.bbox = GridBox {
            left: 0,
            bottom: 0,
            right: 100,
            top: 50,
        };
        a.median_bottom = 0;
        a.median_top = 50;
        a.median_left = 0;
        a.median_right = 100;
        let mut b = ColPartition::new(BlobRegionType::Text, (0, 1));
        b.bbox = GridBox {
            left: 50,
            bottom: 25,
            right: 150,
            top: 75,
        };
        b.median_bottom = 25;
        b.median_top = 75;
        b.median_left = 50;
        b.median_right = 150;
        // Boxes overlap in both axes (x 50..100, y 25..50).
        assert!(a.h_overlaps(&b));
        assert!(a.v_overlaps(&b));
        assert!(b.h_overlaps(&a) && b.v_overlaps(&a));
        // Median overlaps: y 25..50 = 25, x 50..100 = 50.
        assert_eq!(a.v_core_overlap(&b), 25);
        assert_eq!(a.h_core_overlap(&b), 50);

        // A gap above a (y_gap = a.bottom - c.top > 0) breaks the vertical
        // overlap test but not the horizontal one. Note the C++'s VOverlaps
        // is deliberately asymmetric (see its TODO).
        let mut c = ColPartition::new(BlobRegionType::Text, (0, 1));
        c.bbox = GridBox {
            left: 0,
            bottom: -60,
            right: 100,
            top: -30,
        };
        assert!(a.h_overlaps(&c));
        assert!(!a.v_overlaps(&c));
        // With no medians the core overlap is 0.
        assert_eq!(a.v_core_overlap(&c), 0);

        // Singleton detection.
        assert!(!a.is_singleton());
        a.boxes.push(3);
        assert!(a.is_singleton());
    }

    #[test]
    fn partition_type_maps_blob_type_and_flow() {
        // Text follows the flow.
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        assert_eq!(
            p.partition_type(ColumnSpanningType::Flowing),
            PolyBlockType::FlowingText
        );
        assert_eq!(
            p.partition_type(ColumnSpanningType::Heading),
            PolyBlockType::HeadingText
        );
        assert_eq!(
            p.partition_type(ColumnSpanningType::Pullout),
            PolyBlockType::PulloutText
        );
        // Plain text in the column gap is noise.
        assert_eq!(
            p.partition_type(ColumnSpanningType::Noise),
            PolyBlockType::Noise
        );
        p.set_partition_type(ColumnSpanningType::Flowing);
        assert_eq!(p.box_type(), PolyBlockType::FlowingText);

        // Images follow the flow, but survive a noise flow as flowing.
        let simg = ColPartition::new(BlobRegionType::RectImage, (0, 1));
        assert_eq!(
            simg.partition_type(ColumnSpanningType::Flowing),
            PolyBlockType::FlowingImage
        );
        assert_eq!(
            simg.partition_type(ColumnSpanningType::Pullout),
            PolyBlockType::PulloutImage
        );
        assert_eq!(
            simg.partition_type(ColumnSpanningType::Noise),
            PolyBlockType::FlowingImage
        );

        // Lines ignore the flow entirely.
        let line = ColPartition::new(BlobRegionType::HLine, (0, 1));
        assert_eq!(
            line.partition_type(ColumnSpanningType::Noise),
            PolyBlockType::HorzLine
        );
        assert_eq!(
            line.partition_type(ColumnSpanningType::Heading),
            PolyBlockType::HorzLine
        );
        // Blob noise is partition noise whatever the flow.
        let noise = ColPartition::new(BlobRegionType::Noise, (0, 1));
        assert_eq!(
            noise.partition_type(ColumnSpanningType::Flowing),
            PolyBlockType::Noise
        );
        // Vertical text likewise ignores the flow.
        let vert = ColPartition::new(BlobRegionType::VertText, (1, 0));
        assert_eq!(
            vert.partition_type(ColumnSpanningType::Heading),
            PolyBlockType::VerticalText
        );
    }

    #[test]
    fn is_legal_checks_box_margins_and_keys() {
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.bbox = GridBox {
            left: 10,
            bottom: 0,
            right: 60,
            top: 40,
        };
        p.left_margin = 0;
        p.right_margin = 100;
        p.left_key = 10;
        p.right_key = 60;
        assert!(p.is_legal());

        // Margins inside the box are invalid.
        let mut bad = p.clone();
        bad.left_margin = 20;
        assert!(!bad.is_legal());
        let mut bad = p.clone();
        bad.right_margin = 50;
        assert!(!bad.is_legal());

        // Keys inside the box edges are invalid.
        let mut bad = p.clone();
        bad.left_key = 20;
        assert!(!bad.is_legal());
        let mut bad = p.clone();
        bad.right_key = 50;
        assert!(!bad.is_legal());

        // Inverted boxes are invalid.
        let mut bad = p.clone();
        bad.bbox = GridBox {
            left: 60,
            bottom: 0,
            right: 10,
            top: 40,
        };
        assert!(!bad.is_legal());

        // The blob-type predicate LegalColumnCandidate relies on.
        assert!(p.is_text_blob_type());
        p.blob_type = BlobRegionType::RectImage;
        assert!(!p.is_text_blob_type());
    }

    #[test]
    fn matching_columns_compares_the_coarse_edges() {
        let mk = |left: i32, right: i32| {
            let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
            p.bbox = GridBox {
                left,
                bottom: 0,
                right,
                top: 40,
            };
            p.left_key = left;
            p.right_key = right;
            p
        };
        // Edges within one 20-pixel column unit match.
        assert!(mk(100, 200).matching_columns(&mk(105, 205)));
        assert!(mk(100, 200).matching_columns(&mk(100, 200)));
        // A whole column unit apart does not.
        assert!(!mk(100, 200).matching_columns(&mk(150, 250)));
    }

    #[test]
    fn column_range_sets_the_type_from_the_spanning() {
        use crate::textord::colpartitionset::ColPartitionSet;
        // Two columns; the partition sits inside the first one.
        let mut cols = ColPartitionSet::new();
        let mut c1 = ColPartition::new(BlobRegionType::Text, (0, 1));
        c1.bbox = GridBox {
            left: 100,
            bottom: 0,
            right: 200,
            top: 100,
        };
        c1.left_key = 100;
        c1.right_key = 200;
        cols.add_partition(c1);
        let mut c2 = ColPartition::new(BlobRegionType::Text, (0, 1));
        c2.bbox = GridBox {
            left: 300,
            bottom: 0,
            right: 400,
            top: 100,
        };
        c2.left_key = 300;
        c2.right_key = 400;
        cols.add_partition(c2);

        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.bbox = GridBox {
            left: 110,
            bottom: 20,
            right: 190,
            top: 40,
        };
        let (first, last) = p.column_range(300, &cols);
        assert_eq!((first, last), (1, 1), "inside the first real column");
        assert_eq!(
            p.box_type(),
            PolyBlockType::FlowingText,
            "and the type follows"
        );
    }

    #[test]
    fn split_at_moves_the_right_boxes_and_resets_the_margins() {
        let blobs = vec![
            blob(10, 0, 40, 20),
            blob(50, 0, 90, 20),
            blob(100, 0, 140, 20),
        ];
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        for i in 0..3 {
            p.add_box(&blobs, i);
        }
        p.compute_limits(&blobs);
        let right = p.split_at(75, &blobs).expect("the split happens");
        // The left half keeps the first two boxes, the right one the last.
        assert_eq!(p.boxes.len(), 2);
        assert_eq!(right.boxes, vec![2]);
        assert_eq!(p.bbox.left, 10);
        assert_eq!(p.bbox.right, 90);
        assert_eq!(right.bbox.left, 100);
        assert_eq!(right.bbox.right, 140);
        // The margins meet at the split and the tab flags are cleared.
        assert_eq!(p.right_margin, 75);
        assert_eq!(right.left_margin, 75);
        assert!(!p.right_key_tab && !right.left_key_tab);

        // Splits at or beyond the box edges change nothing.
        assert!(p.split_at(5, &blobs).is_none(), "left of the box");
        assert!(p.split_at(1000, &blobs).is_none(), "right of the box");
        assert!(p.split_at(p.bbox.right, &blobs).is_none(), "on the edge");
    }

    #[test]
    fn dominates_in_merge_orders_flows_without_leaders() {
        // LEADER always loses.
        assert!(!dominates_in_merge(
            BlobTextFlowType::Leader,
            BlobTextFlowType::None
        ));
        assert!(dominates_in_merge(
            BlobTextFlowType::None,
            BlobTextFlowType::Leader
        ));
        // Otherwise the enum order decides.
        assert!(dominates_in_merge(
            BlobTextFlowType::StrongChain,
            BlobTextFlowType::Chain
        ));
        assert!(dominates_in_merge(
            BlobTextFlowType::Chain,
            BlobTextFlowType::Chain
        ));
        assert!(!dominates_in_merge(
            BlobTextFlowType::Chain,
            BlobTextFlowType::StrongChain
        ));
    }

    #[test]
    fn absorb_takes_the_boxes_margins_and_flow() {
        let blobs = vec![blob(10, 0, 40, 20), blob(100, 0, 140, 20)];
        let mut left = ColPartition::new(BlobRegionType::Text, (0, 1));
        left.flow = BlobTextFlowType::Chain;
        left.add_box(&blobs, 0);
        left.compute_limits(&blobs);
        left.left_margin = 0;
        left.right_margin = 60;

        let mut right = ColPartition::new(BlobRegionType::Text, (0, 1));
        right.flow = BlobTextFlowType::StrongChain;
        right.add_box(&blobs, 1);
        right.compute_limits(&blobs);
        right.left_margin = 80;
        right.right_margin = 160;

        left.absorb(&right, &blobs, None);
        // Both boxes, and the union of the margins and boxes.
        assert_eq!(left.boxes, vec![0, 1]);
        assert_eq!(left.left_margin, 0);
        assert_eq!(left.right_margin, 160);
        assert_eq!(left.bbox.left, 10);
        assert_eq!(left.bbox.right, 140);
        // The stronger flow dominates.
        assert_eq!(left.flow, BlobTextFlowType::StrongChain);
    }

    #[test]
    fn neighbour_bookkeeping_and_direction_involution() {
        // DirOtherWay is an involution.
        for dir in [
            BlobNeighbourDir::Left,
            BlobNeighbourDir::Below,
            BlobNeighbourDir::Right,
            BlobNeighbourDir::Above,
        ] {
            assert_eq!(dir_other_way(dir_other_way(dir)), dir, "{dir:?}");
        }
        assert_eq!(
            dir_other_way(BlobNeighbourDir::Left),
            BlobNeighbourDir::Right
        );
        assert_eq!(
            dir_other_way(BlobNeighbourDir::Below),
            BlobNeighbourDir::Above
        );

        // Neighbour bookkeeping, as the C++ setters do.
        let mut b = PartBlob::default();
        assert_eq!(b.neighbour(BlobNeighbourDir::Left), None);
        assert!(!b.good_stroke_neighbour(BlobNeighbourDir::Left));
        b.set_neighbour(BlobNeighbourDir::Left, Some(7), true);
        assert_eq!(b.neighbour(BlobNeighbourDir::Left), Some(7));
        assert!(b.good_stroke_neighbour(BlobNeighbourDir::Left));
        assert_eq!(b.neighbour(BlobNeighbourDir::Above), None);
        assert_eq!(b.special_text_type, BlobSpecialTextType::None);
    }

    #[test]
    fn blob_types_take_the_partition_type_but_leaders_keep_their_flow() {
        let mut blobs = vec![blob(0, 0, 10, 10), blob(20, 0, 30, 10)];
        blobs[1].flow = BlobTextFlowType::Leader;
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.add_box(&blobs, 0);
        p.add_box(&blobs, 1);
        p.flow = BlobTextFlowType::StrongChain;
        p.set_blob_types(&mut blobs);
        assert_eq!(blobs[0].flow, BlobTextFlowType::StrongChain);
        assert_eq!(blobs[0].region, BlobRegionType::Text);
        // The leader keeps its own flow but still takes the region type.
        assert_eq!(blobs[1].flow, BlobTextFlowType::Leader);
        assert_eq!(blobs[1].region, BlobRegionType::Text);
    }

    #[test]
    fn leader_detection_tags_gaps_and_accepts_even_dashes() {
        // Fewer than kMinLeaderCount blobs never becomes a leader, though the
        // first phase still tags their flow.
        let mut blobs = vec![blob(0, 0, 4, 10), blob(10, 0, 14, 10)];
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.add_box(&blobs, 0);
        p.add_box(&blobs, 1);
        p.compute_limits(&blobs);
        assert!(!p.mark_as_leader_if_monospaced(&mut blobs));
        assert_eq!(blobs[0].flow, BlobTextFlowType::Neighbours);
        assert_eq!(blobs[1].flow, BlobTextFlowType::Neighbours);

        // Five evenly spaced 4x10 dashes: the gap statistics pass, and the
        // dynamic-programming path runs along the zero-cost gaps to a total
        // cost of 0, well under the blob count, so the row is a leader. The
        // end blobs are within max_step of their neighbours, so none is
        // dropped.
        let mut blobs = vec![
            blob(0, 0, 4, 10),
            blob(10, 0, 14, 10),
            blob(20, 0, 24, 10),
            blob(30, 0, 34, 10),
            blob(40, 0, 44, 10),
        ];
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        for i in 0..5 {
            p.add_box(&blobs, i);
        }
        p.compute_limits(&blobs);
        assert!(p.mark_as_leader_if_monospaced(&mut blobs));
        assert!(p.boxes.len() == 5, "no end blob was dropped");
        for b in &blobs {
            assert_eq!(b.region, BlobRegionType::Text);
            assert_eq!(b.flow, BlobTextFlowType::Leader);
        }
        // The C++ sets the blob region type and flow, not the partition's
        // PolyBlockType, which the later passes derive.
        assert_eq!(p.blob_type(), BlobRegionType::Text);
        assert_eq!(p.flow, BlobTextFlowType::Leader);
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/colpartition_test.cc` (`ColPartitionTest`), ported.
    // Its `TestableColPartition::SetColumnRange(first, last)` is a direct
    // assignment to the port's public `first_column`/`last_column`.
    // ---------------------------------------------------------------------

    fn with_columns(first: i32, last: i32) -> ColPartition {
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.first_column = first;
        p.last_column = last;
        p
    }

    /// `TEST_F(ColPartitionTest, IsInSameColumnAsReflexive)`.
    #[test]
    fn upstream_is_in_same_column_as_reflexive() {
        let a = with_columns(1, 2);
        let b = with_columns(3, 3);
        assert!(a.is_in_same_column_as(&a));
        assert!(b.is_in_same_column_as(&b));
    }

    /// `TEST_F(ColPartitionTest, IsInSameColumnAsBorders)` — sharing one
    /// column counts; being wholly to the side does not.
    #[test]
    fn upstream_is_in_same_column_as_borders() {
        let a = with_columns(0, 1);
        let b = with_columns(1, 2);
        let c = with_columns(2, 3);
        let d = with_columns(4, 5);
        assert!(a.is_in_same_column_as(&b));
        assert!(b.is_in_same_column_as(&a));
        assert!(!c.is_in_same_column_as(&d));
        assert!(!d.is_in_same_column_as(&c));
        assert!(!a.is_in_same_column_as(&d));
    }

    /// `TEST_F(ColPartitionTest, IsInSameColumnAsSuperset)`.
    #[test]
    fn upstream_is_in_same_column_as_superset() {
        let a = with_columns(4, 7);
        let b = with_columns(2, 8);
        assert!(a.is_in_same_column_as(&b));
        assert!(b.is_in_same_column_as(&a));
    }

    /// `TEST_F(ColPartitionTest, IsInSameColumnAsPartialOverlap)`.
    #[test]
    fn upstream_is_in_same_column_as_partial_overlap() {
        let a = with_columns(3, 8);
        let b = with_columns(6, 10);
        assert!(a.is_in_same_column_as(&b));
        assert!(b.is_in_same_column_as(&a));
    }
}
