//! The page-level wiring PSM 3/4/5/11/13 need: from a binary page image to the
//! text lines the recogniser runs on, following Tesseract's
//! `AutoPageSeg` → `SetupPageSegAndDetectOrientation` → `ColumnFinder` chain.
//!
//! The chain is built up a stage at a time; each stage below is a faithful port
//! of the corresponding C++ step, and the stages that are still to come are
//! named where they belong.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::pix::binary::PixBinary;
use crate::textord::blobgrid::{BlobGrid, GridBox};
use crate::textord::makerow::BlobBox;
use crate::textord::tabvector::TabVector;

/// What the first stage of the page pipeline produces: the page with its rule
/// lines taken out, the rule lines themselves, and the vertical direction they
/// imply.
pub struct PageWithRuleLines {
    /// The page image with the lines, their joins and their residue removed.
    pub pix: PixBinary,
    /// The vertical rule lines (`v_lines`).
    pub v_lines: Vec<TabVector>,
    /// The horizontal rule lines (`h_lines`).
    pub h_lines: Vec<TabVector>,
    /// The summed vertical direction (`vertical_x`, `vertical_y`).
    pub vertical: (i32, i32),
}

/// `SetupPageSegAndDetectOrientation`'s first step (pagesegmain.cpp:287):
/// `LineFinder::FindAndRemoveLines` on the page, which both finds the rule and
/// separator lines and takes them out of the image, leaving the text for the
/// connected components that follow.
///
/// `col_find_enabled` is `PSM_COL_FIND_ENABLED` for the mode being run: without
/// it the vertical lines are dropped, as they are only needed to find columns.
pub fn find_and_remove_rule_lines(
    pix: &PixBinary,
    resolution: i32,
    col_find_enabled: bool,
) -> PageWithRuleLines {
    let mut cleaned = pix.clone();
    let (v_lines, h_lines, vertical_x, vertical_y) =
        crate::textord::linefind::find_and_remove_lines(resolution, &mut cleaned);
    let mut v_lines = v_lines;
    if !col_find_enabled {
        v_lines.clear();
    }
    PageWithRuleLines {
        pix: cleaned,
        v_lines,
        h_lines,
        vertical: (vertical_x, vertical_y),
    }
}

/// The page's blob boxes and orders, as `find_components` leaves them: the
/// graded components, their boxes, and the orders the later stages walk them in.
pub struct PageBlobs {
    /// Every component's box, in the grid's coordinates. The orders below index
    /// this one arena.
    pub boxes: Vec<GridBox>,
    /// The components' ink areas, parallel to `boxes`: the grading
    /// (`filter_noise_blobs`) weighs them against their boxes.
    pub areas: Vec<i32>,
    /// `normal_order` — the medium (good) components, in reading order.
    pub normal_order: Vec<usize>,
    /// `large_order` — the components that are oversized.
    pub large_order: Vec<usize>,
    /// `noise_order` — the components graded as noise.
    pub noise_order: Vec<usize>,
    /// `small_order` — the components graded as small.
    pub small_order: Vec<usize>,
    /// `image_order` — the components inside the image mask (empty until the
    /// image finder is wired here).
    pub image_order: Vec<usize>,
    /// The page's traced outlines (`C_BLOB`s), which the blobs link into by
    /// index — the port's stand-in for the C++'s `BLOBNBOX::cblob()`.
    pub outlines: Vec<crate::ccstruct::coutln::CBlob>,
    /// `line_size`/`line_spacing`/`max_blob_size` from the blob grading.
    pub line_size: f32,
    pub line_spacing: f32,
    pub max_blob_size: f32,
}

impl PageBlobs {
    /// The blob arena the layout passes work on: one `PartBlob` per graded
    /// component, with the noise ones carrying the noise region type the chains
    /// skip over, and every blob's stroke widths measured from `pix` — the text
    /// chains weigh neighbours by them, so without them nothing links up.
    pub fn part_blobs(&mut self, pix: &PixBinary) -> Vec<crate::textord::colpartition::PartBlob> {
        let mut parts: Vec<crate::textord::colpartition::PartBlob> = self
            .boxes
            .iter()
            .map(|b| crate::textord::colpartition::PartBlob {
                bbox: *b,
                ..Default::default()
            })
            .collect();
        for &i in &self.noise_order {
            parts[i].region = crate::textord::colpartition::BlobRegionType::Noise;
        }
        crate::textord::tordmain::set_stroke_widths(pix, &mut parts);
        // The page's outlines, traced once for the blobs that read them: each
        // blob links to the loop enclosing it. The C++'s blobs own their
        // outlines because its whole pipeline walks them; the port's boxes are
        // authoritative, so the outlines stay a side channel.
        self.outlines = crate::textord::scanedg::block_edges(pix)
            .into_iter()
            .map(|outer| crate::ccstruct::coutln::CBlob::new(vec![outer]))
            .collect();
        crate::textord::scanedg::link_blob_outlines(&mut parts, &self.outlines);
        parts
    }
}

/// The C++ `find_components` (ccmain/tessbox.cpp): the cleaned page's outline
/// chains are captured into blobs — an outer loop owns the loops nested inside
/// it (so a ring around a word is one blob, not the ring plus its letters) —
/// then `filter_blobs` splits them into the medium, noise, small and large
/// lists and estimates the line size and spacing. The four orders index one
/// arena of boxes.
pub fn find_components(pix: &PixBinary, params: &crate::textord::TextordParams) -> PageBlobs {
    find_components_from(
        crate::textord::tordmain::outline_blobs_from_pix(pix),
        pix,
        params,
    )
}

/// [`find_components`] over an explicit blob source. The outline-nested
/// `extract_edges` grouping is the C++ default, but the vertical sparse path
/// reads the page turned a quarter and needs the connected-component set the
/// C++'s `CorrectOrientation` rotates (the outline grouping is
/// orientation-sensitive around a stem and its dot).
pub fn find_components_from(
    source: Vec<crate::textord::tordmain::Blob>,
    pix: &PixBinary,
    params: &crate::textord::TextordParams,
) -> PageBlobs {
    use crate::textord::tordmain::{GradedBlobs, filter_blobs};
    let mut graded = GradedBlobs {
        blobs: source,
        ..Default::default()
    };
    filter_blobs(&mut graded, params);
    // The blob box is in Leptonica coordinates (y down); the port's grid boxes
    // are y-up, as the C++'s TBOX is, so the y has to be flipped on the way in —
    // otherwise every Above/Below test and vertical gap comes out inverted.
    let to_grid = |b: &crate::textord::makerow::BlobBox, page_height: i32| GridBox {
        left: b.x,
        bottom: page_height - (b.y + b.h),
        right: b.x + b.w,
        top: page_height - b.y,
    };
    let mut boxes: Vec<GridBox> = Vec::new();
    let mut areas: Vec<i32> = Vec::new();
    let mut normal_order: Vec<usize> = Vec::new();
    let mut large_order: Vec<usize> = Vec::new();
    let mut noise_order: Vec<usize> = Vec::new();
    let mut small_order: Vec<usize> = Vec::new();
    for b in &graded.blobs {
        normal_order.push(boxes.len());
        boxes.push(to_grid(&b.bbox, pix.height));
        areas.push(b.area);
    }
    for b in &graded.large {
        large_order.push(boxes.len());
        boxes.push(to_grid(&b.bbox, pix.height));
        areas.push(b.area);
    }
    for b in &graded.noise {
        noise_order.push(boxes.len());
        boxes.push(to_grid(&b.bbox, pix.height));
        areas.push(b.area);
    }
    for b in &graded.small {
        small_order.push(boxes.len());
        boxes.push(to_grid(&b.bbox, pix.height));
        areas.push(b.area);
    }
    PageBlobs {
        boxes,
        areas,
        normal_order,
        large_order,
        noise_order,
        small_order,
        image_order: Vec::new(),
        outlines: Vec::new(),
        line_size: graded.line_size,
        line_spacing: graded.line_spacing,
        max_blob_size: graded.max_blob_size,
    }
}

/// The grid every stage shares, over the whole page.
///
/// The C++ uses no fixed constant here: `SetupPageSegAndDetectOrientation`
/// passes the estimated **line size** as the grid size to the `ColumnFinder`
/// (which forwards it to the `TabFind`), so the cells end up line-height sized.
pub fn page_grid(pix: &PixBinary, gridsize: i32) -> BlobGrid {
    BlobGrid::new(
        gridsize.max(1),
        (0, 0),
        (pix.width.max(1), pix.height.max(1)),
    )
}

/// The tab finder's state after the initial pass: the vectors it found, the
/// tab boxes, and the vertical direction it settled on.
pub struct PageTabFind {
    pub tabfind: crate::textord::tabfind::TabFind,
    pub grid: BlobGrid,
}

/// The C++ `ColumnFinder`'s opening move (colfind.cpp): the components become
/// `PartBlob`s, the grid takes them, the rule lines the line finder produced are
/// registered as frozen tab vectors, and `TabFind::FindInitialTabVectors` looks
/// for the tab stops the page's text is aligned to.
///
/// `min_gutter_width` and `tabfind_aligned_gap_fraction` are the page
/// parameters the C++ threads down from `textord_tabfind_aligned_gap_fraction`.
#[allow(clippy::too_many_arguments)]
pub fn find_page_tab_vectors(
    pix: &PixBinary,
    blobs: &mut [crate::textord::colpartition::PartBlob],
    page: &PageWithRuleLines,
    page_blobs: &PageBlobs,
    gridsize: i32,
    min_gutter_width: i32,
    tabfind_aligned_gap_fraction: f64,
) -> PageTabFind {
    let mut grid = page_grid(pix, gridsize);
    let mut tabfind = crate::textord::tabfind::TabFind::new(
        (0, 0),
        (pix.width.max(1), pix.height.max(1)),
        page.vertical,
    );
    // The rule lines are frozen tab vectors, so they never refit.
    tabfind.register_rule_lines(
        &page.v_lines,
        page.vertical.0,
        page.vertical.1,
        &page_blobs.boxes,
    );
    tabfind.find_initial_tab_vectors(
        blobs,
        &page_blobs.boxes,
        &mut grid,
        Some(&page_blobs.image_order),
        min_gutter_width,
        tabfind_aligned_gap_fraction,
    );
    PageTabFind { tabfind, grid }
}

/// `make_rows(ICOORD page_tr, TO_BLOCK_LIST *port_blocks)` (makerow.cpp:224):
/// turn the blocks' blobs into text rows.
///
/// The C++ runs the initial pass over every block, computes the page skew from
/// all the blocks' rows, then runs the cleanup chain over every block with that
/// page-wide skew — not a per-block skew.
pub fn make_page_rows(
    page_blocks: &mut PageBlocks,
    blobs: &[crate::textord::colpartition::PartBlob],
    page_height: i32,
    page_blobs: &PageBlobs,
    params: &crate::textord::TextordParams,
) {
    use crate::textord::makerow::{
        AssignPass, assign_blobs_to_rows_ex, cleanup_rows_making, compute_page_skew, fit_lms_line,
    };
    // Pass 0 for every block, keeping the boxes it did not put in a row: the
    // C++ threads that same remaining list into the cleanup, and rebuilding the
    // block's whole blob list here instead would put the assigned blobs into the
    // rows a second time.
    //
    // Each block is GRADED FIRST, the way the C++ grades every TO_BLOCK before
    // make_rows (textord.cpp:194, "Filter_blobs sets up the TO_BLOCKs the same
    // as find_components does"): filter_blobs splits the block's blobs into
    // medium/noise/small/large and derives line_size and line_spacing from the
    // block's own medium heights. The page-level figures mix all the blocks,
    // and seeding every block with them held the left column at the right
    // column's sizes.
    let mut leftovers: Vec<Vec<BlobBox>> = Vec::with_capacity(page_blocks.to_blocks.len());
    let mut seeds: Vec<crate::textord::makerow::BlockMetrics> =
        Vec::with_capacity(page_blocks.to_blocks.len());
    let mut blocks_large: Vec<Vec<BlobBox>> = Vec::with_capacity(page_blocks.to_blocks.len());
    let mut blocks_noise: Vec<Vec<BlobBox>> = Vec::with_capacity(page_blocks.to_blocks.len());
    let mut blocks_small: Vec<Vec<BlobBox>> = Vec::with_capacity(page_blocks.to_blocks.len());
    for to_block in page_blocks.to_blocks.iter_mut() {
        // The grid box is y-up; the row-making box is in image coordinates, as
        // the C++'s BLOBNBOX is not. The source link travels inside the box —
        // the passes that move blobs between lists read it.
        let mut graded = crate::textord::tordmain::GradedBlobs {
            blobs: to_block
                .blobs
                .iter()
                .map(|&i| {
                    let g = blobs[i].bbox;
                    crate::textord::tordmain::Blob {
                        bbox: BlobBox {
                            source: Some(i),
                            flow: blobs[i].flow,
                            ..BlobBox::new(g.left, page_height - g.top, g.width(), g.height())
                        },
                        area: page_blobs.areas[i],
                        flow: blobs[i].flow,
                    }
                })
                .collect(),
            ..Default::default()
        };
        crate::textord::tordmain::filter_blobs(&mut graded, params);
        seeds.push(crate::textord::makerow::BlockMetrics {
            line_size: graded.line_size,
            line_spacing: graded.line_spacing,
            max_blob_size: graded.max_blob_size,
            baseline_offset: 0.0,
            key_row: 0,
            params: *params,
        });
        blocks_large.push(graded.large.iter().map(|b| b.bbox).collect());
        blocks_noise.push(graded.noise.iter().map(|b| b.bbox).collect());
        blocks_small.push(graded.small.iter().map(|b| b.bbox).collect());
        let mut boxes: Vec<BlobBox> = graded.blobs.iter().map(|b| b.bbox).collect();
        let mut rows: Vec<crate::textord::makerow::ToRow> = Vec::new();
        assign_blobs_to_rows_ex(
            &mut boxes,
            &mut rows,
            page_height,
            &seeds[seeds.len() - 1],
            AssignPass::initial(),
        );
        for row in rows.iter_mut() {
            fit_lms_line(row, page_height);
        }
        to_block.rows = rows;
        leftovers.push(boxes); // what pass 0 left unassigned
    }

    // The page skew, computed globally over every block's rows.
    let all_rows: Vec<crate::textord::makerow::ToRow> = page_blocks
        .to_blocks
        .iter()
        .flat_map(|tb| tb.rows.iter().cloned())
        .collect();
    let (port_m, _port_err) = compute_page_skew(&all_rows, params);

    // The cleanup chain for every block, with the page-wide skew, fed by the
    // boxes pass 0 left over plus the block's own noise/small/large lists. Each
    // block refines its OWN line metrics, seeded from its own filter_blobs: the
    // C++'s cleanup_rows_making works on the TO_BLOCK's own fields and its
    // compute_row_stats writes the median row spacing back into
    // block->line_size (makerow.cpp:1195-1215) — the value the x-height pass
    // measures with (get_min_max_xheight scales the range off it).
    for (block_index, to_block) in page_blocks.to_blocks.iter_mut().enumerate() {
        let mut boxes = std::mem::take(&mut leftovers[block_index]);
        let mut large = std::mem::take(&mut blocks_large[block_index]);
        let mut noise = std::mem::take(&mut blocks_noise[block_index]);
        let mut small = std::mem::take(&mut blocks_small[block_index]);
        let mut metrics = seeds[block_index];
        cleanup_rows_making(
            &mut to_block.rows,
            &mut boxes,
            &mut large,
            &mut noise,
            &mut small,
            port_m,
            &mut metrics,
            page_height,
        );
        to_block.line_size = metrics.line_size;
        to_block.line_spacing = metrics.line_spacing;
        to_block.max_blob_size = metrics.max_blob_size;
    }
}

/// What `FindBlocks` produces: the blocks and the `TO_BLOCK`s beside them.
pub struct PageBlocks {
    pub blocks: Vec<crate::textord::workingpartset::Block>,
    pub to_blocks: Vec<crate::textord::workingpartset::ToBlock>,
    /// `ColumnFinder::GetDeskewVectors`'s reskew — the rotation
    /// `RotateAndReskewBlocks` stores on every block's `skew()` and the inverse
    /// of the deskew applied to the blobs. `ColumnFinder`'s constructor starts
    /// it at (1, 0), and the tab-vector pass replaces it (including when the
    /// skew is too large and the C++ returns false after computing it).
    pub reskew: (f32, f32),
    /// `ColumnFinder::FindBlocks` returned 0 because `MakeColumns` failed
    /// (colfind.cpp:363-367), which is the only path that prints
    /// `Empty page!!`. A page can also end up with no blocks after a
    /// successful column pass; that one is silent.
    pub empty_page: bool,
}

/// `ColumnFinder::FindBlocks` (colfind.cpp:286) for the multi-block page modes,
/// following the C++ order once the components and the tab vectors are in
/// place: grade the blobs into partitions with the projection, find the tab
/// vectors and the deskew, build the column sets, run the grid passes, refine
/// the partners, release the blobs, and transform what is left into blocks.
///
/// Two inputs the C++ threads through are absent here and named where they
/// matter: the photo mask (the non-text map is empty, which is the C++'s
/// `nullptr` case) and the table finder (`textord_tabfind_find_tables` is off,
/// so it is not run).
#[allow(clippy::too_many_arguments)]
pub fn find_page_blocks(
    pix: &PixBinary,
    blobs: &mut [crate::textord::colpartition::PartBlob],
    page: &PageWithRuleLines,
    page_blobs: &PageBlobs,
    gridsize: i32,
    resolution: i32,
    min_gutter_width: i32,
    aligned_gap_fraction: f64,
    sparse: bool,
    col_find_enabled: bool,
) -> PageBlocks {
    use crate::textord::colfind::{ColFinder, find_blocks_core, transform_to_blocks};
    use crate::textord::strokewidth::{
        StrokeWidth, blank_image_in_between, count_pixels_in_rotated_box,
    };
    use crate::textord::tabfind::TabFind;
    use crate::textord::textlineprojection::TextlineProjection;

    let bleft = (0, 0);
    let tright = (pix.width.max(1), pix.height.max(1));
    let image_box = GridBox {
        left: bleft.0,
        bottom: bleft.1,
        right: tright.0,
        top: tright.1,
    };
    let gridsize = gridsize.max(1);
    let base = crate::textord::blobgrid::GridBase::new(gridsize, bleft, tright);
    let mut finder = ColFinder::new(&base, resolution);
    let mut grid = page_grid(pix, gridsize);
    // The image-frame box of every blob. `TabFind::Deskew` rotates the
    // BLOBNBOX boxes only; the C_BLOB outlines stay in image coordinates, and
    // `RotateAndExplodeBlobList` gets the boxes back from them with
    // `compute_bounding_box` (colfind.cpp:1509-1540). The port's blobs carry
    // no outlines, so the boxes are kept here instead.
    let image_boxes: Vec<GridBox> = blobs.iter().map(|b| b.bbox).collect();
    let mut tabfind = TabFind::new(bleft, tright, page.vertical);
    tabfind.register_rule_lines(
        &page.v_lines,
        page.vertical.0,
        page.vertical.1,
        &page_blobs.boxes,
    );

    // The non-text map: no photo mask means nothing is non-text, which is what
    // the C++ does with a null mask.
    let nontext = |_x: i32, _y: i32| false;
    let rotation = (1.0f64, 0.0f64);
    // The blobs carry no outlines in this port, so the outline callback answers
    // with the box's perimeter and area, which is what the stroke-width search
    // measures.
    // The callback cannot borrow the blobs, which the grading pass below takes
    // mutably, so it works from a copy of their boxes.
    let blob_boxes: Vec<GridBox> = blobs.iter().map(|b| b.bbox).collect();
    let outline = move |b: usize| -> (i32, i32) {
        let boxed = blob_boxes[b];
        (
            2 * (boxed.width() + boxed.height()),
            boxed.width() * boxed.height(),
        )
    };
    let count_pixels =
        |boxed: &GridBox| count_pixels_in_rotated_box(boxed, &image_box, rotation, &nontext);
    let blank_in_between =
        |a: &GridBox, b: &GridBox| blank_image_in_between(a, b, &image_box, rotation, &nontext);

    // Grade the blobs into partitions: the stroke-width pass builds the text
    // chains, merges them, and the projection evaluates each partition.
    let mut projection = TextlineProjection::new(resolution);
    let mut stroke_width = StrokeWidth::new(page_grid(pix, gridsize));
    let mut big_parts: Vec<crate::textord::colpartition::ColPartition> = Vec::new();
    // The C++'s SetupAndFilterNoise sets the blobs' rule edges before anything
    // else: with no tab vectors yet they are the page's own edges, and the
    // neighbour search refuses any candidate outside them — leaving them zero
    // would refuse every candidate. Then it runs a preliminary stroke-width
    // neighbour detection over the medium blobs: the blobs go into that grid and
    // their neighbours are set from it.
    // `SetBlockRuleEdges` covers all four lists (tabfind.cpp:127-133); the
    // leader pass runs over the small/noise blobs, so they need their rules
    // just as much as the medium ones.
    tabfind.set_blob_rule_edges(blobs, &page_blobs.normal_order);
    tabfind.set_blob_rule_edges(blobs, &page_blobs.large_order);
    tabfind.set_blob_rule_edges(blobs, &page_blobs.small_order);
    tabfind.set_blob_rule_edges(blobs, &page_blobs.noise_order);
    // `FindLeaderPartitions` first: leader dots/dashes are small/noise blobs,
    // marked `BTFT_LEADER` so the row passes can keep them and
    // `mark_repeated_chars` can exclude them from the x-height statistics.
    // It also inserts the normal blobs and marks the blobs beside each leader
    // (`MarkLeaderNeighbours`), which is what later makes the adjacent parts
    // unknown rather than text.
    let normal_boxes: Vec<crate::textord::blobgrid::GridBox> = page_blobs
        .normal_order
        .iter()
        .map(|&b| blobs[b].bbox)
        .collect();
    let (leader_parts, to_blobs, to_small) = stroke_width.find_leader_partitions(
        blobs,
        &page_blobs.small_order,
        &page_blobs.noise_order,
        &normal_boxes,
        0,
    );
    // The lists as FindLeadersAndMarkNoise leaves them (strokewidth.cpp:
    // 490-520): the non-leader small blobs (dashes, commas, broken characters)
    // join the end of the block's blobs, the small list keeps only leaders, and
    // the leaders and joined blobs leave the noise list for the small list.
    let mut normal_order: Vec<usize> = page_blobs.normal_order.clone();
    normal_order.extend_from_slice(&to_blobs);
    let mut small_order: Vec<usize> = page_blobs
        .small_order
        .iter()
        .copied()
        .filter(|b| !to_blobs.contains(b))
        .collect();
    small_order.extend_from_slice(&to_small);
    let noise_order: Vec<usize> = page_blobs
        .noise_order
        .iter()
        .copied()
        .filter(|b| !to_small.contains(b))
        .collect();
    // `FindLeaderPartitions` inserts the leader runs into the grid before the
    // grading pass; they act as image neighbours during region smoothing and
    // become their own blocks.
    for part in leader_parts {
        finder.part_grid.insert_partition(part);
    }
    // Preliminary stroke-width neighbour detection over the medium blobs.
    stroke_width.grid.clear_cells();
    for &b in &page_blobs.normal_order {
        stroke_width
            .grid
            .insert_box_with_id(blobs[b].bbox, b, true, true);
    }
    stroke_width.set_neighbours_on_medium_blobs(blobs, &page_blobs.normal_order);
    stroke_width.grade_blobs_into_partitions_with_projection(
        &mut finder.part_grid,
        &mut projection,
        blobs,
        &normal_order,
        &page_blobs.large_order,
        &noise_order,
        false, // not CJK
        false,
        false,
        true,
        (rotation.0 as f32 as f64, rotation.1 as f32 as f64),
        &image_box,
        &nontext,
        &count_pixels,
        &blank_in_between,
        &outline,
        0,
        &mut big_parts,
    );
    // The sparse modes leave the rest of the layout analysis out
    // (colfind.cpp:296-447): every partition vaguely like text becomes a block
    // of its own with its boxes as one row, and the grid is emptied.
    if sparse {
        // The sparse extraction turns each partition into its own block.
        let (blocks, to_blocks) = crate::textord::colpartition::extract_partitions_as_blocks(
            &mut finder.part_grid,
            blobs,
            pix.height,
        );

        let blocks = PageBlocks {
            blocks,
            to_blocks,
            reskew: (1.0, 0.0),
            empty_page: false,
        };
        return blocks;
    }
    // The tab vectors, the skew estimate and the deskew of the tabs, blobs and
    // partitions — or, when `PSM_COL_FIND_ENABLED` is off, no tab stops at all:
    // just the grid the same pass would have made (colfind.cpp:343-347).
    let mut hlines = page.h_lines.clone();
    if col_find_enabled {
        let _rotations = tabfind.find_tab_vectors_for_block(
            blobs,
            &page_blobs.boxes,
            &mut grid,
            &page_blobs.image_order,
            &normal_order,
            &small_order,
            &noise_order,
            &mut hlines,
            &mut finder.part_grid,
            min_gutter_width,
            aligned_gap_fraction,
        );
    } else {
        let _rotations = tabfind.dont_find_tab_vectors(
            blobs,
            &mut grid,
            &page_blobs.image_order,
            &normal_order,
        );
    }
    let reskew = tabfind
        .last_deskew_vectors
        .unwrap_or(((1.0, 0.0), (1.0, 0.0)))
        .1;
    // `TabFind::CommonWidth` over a copy of the widths: the passes below hold the
    // finder mutably, so the predicate cannot borrow it.
    let column_widths = tabfind.column_widths.clone();
    let common_width = move |width: i32| {
        let width = width / crate::textord::colpartition::K_COLUMN_WIDTH_FACTOR;
        column_widths
            .iter()
            .any(|&(first, second)| first - 1 <= width && width <= second + 1)
    };
    // With the tab vectors in place the rule edges are tightened to them.
    tabfind.set_blob_rule_edges(blobs, &normal_order);
    crate::textord::colpartitiongrid::set_tab_stops(
        &mut finder.part_grid,
        &mut tabfind,
        &common_width,
    );

    // The column sets the grid passes need.
    let made_columns = finder.make_columns(false, &common_width);
    if !made_columns {
        // An empty page: no columns at all.
        return PageBlocks {
            blocks: Vec::new(),
            to_blocks: Vec::new(),
            reskew,
            empty_page: true,
        };
    }

    // The dead vectors are the separators and the unpartnered vectors.
    let dead_vectors: Vec<crate::textord::tabvector::TabVector> = tabfind
        .dead_vectors
        .iter()
        .filter_map(|&i| tabfind.vectors.get(i).cloned())
        .collect();

    find_blocks_core(
        &mut finder,
        &mut tabfind,
        blobs,
        &mut grid,
        &page_blobs.image_order,
        &normal_order,
        &noise_order,
        &hlines,
        &dead_vectors,
        &projection,
        &common_width,
    );

    // The partner passes and the cleanup, then the transform into blocks.
    // The C++ deletes the unknown parts BEFORE building the partner chains:
    // GridRemoveUnderlinePartitions and DeleteUnknownParts run first
    // (colfind.cpp:436-439), then FindPartitionPartners, FindFigureCaptions
    // and RefinePartitionPartners refine the survivors into one-to-one
    // links, then SmoothPartnerRuns. Refining with the unknowns still in the
    // grid lets them into the partner lists and shatters the blocks.
    finder.part_grid.delete_unknown_parts(blobs);
    crate::textord::colpartitiongrid::find_partition_partners(&mut finder.part_grid);
    finder.part_grid.find_figure_captions(blobs);
    crate::textord::colpartitiongrid::refine_partition_partners(&mut finder.part_grid, blobs, true);
    finder.smooth_partner_runs();
    crate::textord::colfind::release_blobs_and_cleanup_unused(blobs, &[&normal_order]);

    let mut parts = finder.part_grid.take_partitions();
    let (blocks, mut to_blocks) = transform_to_blocks(&mut finder, &mut parts, blobs);
    finder.part_grid.restore_partitions(parts);
    // `RotateAndReskewBlocks` (colfind.cpp:472): the blocks were found on the
    // deskewed page; turn them back by the reskew and return their blobs to
    // the image frame, so the rows are made where the ink really is. Without
    // this, a skewed scan's rows were cut from the image along deskewed
    // boxes, losing the far end of every long line.
    let (mut deskew_v, mut reskew_v) = tabfind
        .last_deskew_vectors
        .unwrap_or(((1.0, 0.0), (1.0, 0.0)));
    crate::textord::workingpartset::rotate_and_reskew_blocks(
        false,
        &mut to_blocks,
        blobs,
        (1.0, 0.0),
        (1.0, 0.0),
        (1.0, 0.0),
        &mut deskew_v,
        &mut reskew_v,
    );
    // Every later stage — the row making, which also reads the page's small
    // and noise lists, and the crops — works in the image frame, so every blob
    // goes back, not only the blocks' own lists.
    for (b, &ib) in blobs.iter_mut().zip(image_boxes.iter()) {
        b.bbox = ib;
    }
    PageBlocks {
        blocks,
        to_blocks,
        reskew,
        empty_page: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_lines_are_found_and_taken_out_of_the_page() {
        // A page with a horizontal rule across it and some text-like marks.
        // The rule is a few pixels thick, like a printed rule: a one-pixel line
        // would be cut into kCrackSpacing-long pieces by the line finder (which
        // cracks every line so the components can be measured without outlines),
        // and pieces that short fall below kVLineMinLength.
        let mut pix = PixBinary::new(600, 400);
        for y in 200..204 {
            for x in 20..580 {
                pix.set(x, y);
            }
        }
        // Two vertical stubs cross the rule, so the middle piece meets two
        // intersections, which is the other way the C++ accepts a line vector.
        for y in 120..280 {
            for x in 280..284 {
                pix.set(x, y);
            }
            for x in 400..404 {
                pix.set(x, y);
            }
        }
        let page = find_and_remove_rule_lines(&pix, 300, true);
        // The thicker rule is one component, so it clears the minimum length
        // and is removed; sample a row inside it.
        assert_eq!(page.pix.get(250, 201), 0, "the rule was removed");
        assert_eq!(page.pix.get(550, 202), 0, "the rule was removed");
        // The crossing stubs are not lines themselves and survive.
        assert_ne!(page.pix.get(282, 150), 0, "the stub is still there");
        assert!(!page.h_lines.is_empty(), "the rule was found");
    }

    #[test]
    fn components_are_ordered_and_boxed() {
        let mut pix = PixBinary::new(120, 80);
        for y in 10..20 {
            for x in 10..25 {
                pix.set(x, y);
            }
        }
        for y in 40..50 {
            for x in 60..80 {
                pix.set(x, y);
            }
        }
        let blobs = find_components(&pix, &crate::textord::TextordParams::default());
        assert_eq!(blobs.boxes.len(), 2);
        // The grading puts each component in exactly one of the four orders;
        // which one depends on its size relative to the page's line size.
        assert_eq!(
            blobs.normal_order.len()
                + blobs.large_order.len()
                + blobs.noise_order.len()
                + blobs.small_order.len(),
            2,
            "both components are graded into some order"
        );
    }

    #[test]
    fn the_page_grid_covers_the_page() {
        let pix = PixBinary::new(1000, 500);
        // The C++ passes the estimated line size here: 40 pixels.
        let grid = page_grid(&pix, 40);
        assert_eq!(grid.base.gridsize, 40);
        assert_eq!(grid.base.bleft, (0, 0));
        assert_eq!(grid.base.tright, (1000, 500));
    }
}
