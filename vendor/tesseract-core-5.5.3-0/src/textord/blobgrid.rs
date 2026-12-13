//! Port of textord/blobgrid.{h,cpp} with the `GridBase` geometry from
//! textord/bbgrid.{h,cpp}: a uniform pixel grid whose cells hold blob
//! indices for fast neighbour access.
//!
//! Everything here works in **Tesseract coordinates** (y up from the page
//! bottom), like the C++; `GridBox::from_blob` converts a top-down
//! `BlobBox` once at the boundary.
//!
//! Cell lists are kept sorted with the C++ `SortByBoxLeft` ordering
//! (left, then right, then bottom, then top — bbgrid.h:366). `InsertBBox`
//! spreads a box over every cell it covers when the caller asks for it;
//! `RemoveBBox` always scans the full covered range, as the C++ does.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::makerow::BlobBox;

/// `GridBase` (bbgrid.cpp:41) — the geometry shared by all grids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridBase {
    pub gridsize: i32,
    pub gridwidth: i32,
    pub gridheight: i32,
    /// Bottom-left of everything in the grid (pixels, y up).
    pub bleft: (i32, i32),
    /// Top-right of everything in the grid (pixels, y up).
    pub tright: (i32, i32),
}

impl GridBase {
    /// `GridBase::Init`: the C++ divides rounding up, forcing gridsize ≥ 1.
    pub fn new(gridsize: i32, bleft: (i32, i32), tright: (i32, i32)) -> Self {
        let gridsize = if gridsize == 0 { 1 } else { gridsize };
        let gridwidth = (tright.0 - bleft.0 + gridsize - 1) / gridsize;
        let gridheight = (tright.1 - bleft.1 + gridsize - 1) / gridsize;
        GridBase {
            gridsize,
            // A degenerate extent would leave the C++ with a 0-sized grid;
            // clamp so the clipping below stays meaningful.
            gridwidth: gridwidth.max(1),
            gridheight: gridheight.max(1),
            bleft,
            tright,
        }
    }

    /// `GridBase::GridCoords` — the cell containing a pixel coordinate.
    pub fn grid_coords(&self, x: i32, y: i32) -> (i32, i32) {
        let gx = (x - self.bleft.0) / self.gridsize;
        let gy = (y - self.bleft.1) / self.gridsize;
        self.clip_grid_coords(gx, gy)
    }

    /// `GridBase::ClipGridCoords`.
    pub fn clip_grid_coords(&self, x: i32, y: i32) -> (i32, i32) {
        (
            x.clamp(0, self.gridwidth - 1),
            y.clamp(0, self.gridheight - 1),
        )
    }

    pub fn cell_count(&self) -> usize {
        (self.gridwidth * self.gridheight) as usize
    }

    #[inline]
    pub fn cell_index(&self, gx: i32, gy: i32) -> usize {
        (gy * self.gridwidth + gx) as usize
    }
}

/// A blob box in Tesseract coordinates (y up), the form the grid uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridBox {
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
    pub top: i32,
}

impl GridBox {
    /// Convert a top-down `BlobBox` (leptonica y growing downward).
    pub fn from_blob(b: &BlobBox, page_height: i32) -> Self {
        GridBox {
            left: b.x,
            bottom: page_height - (b.y + b.h),
            right: b.x + b.w,
            top: page_height - b.y,
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.top - self.bottom
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.bottom && y < self.top
    }

    pub fn overlaps(&self, other: &GridBox) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.bottom < other.top
            && other.bottom < self.top
    }

    /// `TBOX::major_x_overlap` (rect.h:419): the shared length is counted down
    /// from `other`'s width, then compared against the *integer halves*.
    ///
    /// The halves matter: `overlap >= width / 2` truncates, while comparing
    /// twice the overlap against the smaller width rounds up, and the two
    /// disagree whenever that width is odd and the share is exactly half.
    /// `makerow.rs` carries the same warning for its own copy of this function.
    pub fn major_x_overlap(&self, other: &GridBox) -> bool {
        let mut overlap = other.width();
        if self.left > other.left {
            overlap -= self.left - other.left;
        }
        if self.right < other.right {
            overlap -= other.right - self.right;
        }
        overlap >= other.width() / 2 || overlap >= self.width() / 2
    }

    /// `TBOX::major_y_overlap` (rect.h:445): the same as
    /// [`GridBox::major_x_overlap`] on the y axis.
    pub fn major_y_overlap(&self, other: &GridBox) -> bool {
        let mut overlap = other.height();
        if self.bottom > other.bottom {
            overlap -= self.bottom - other.bottom;
        }
        if self.top < other.top {
            overlap -= other.top - self.top;
        }
        overlap >= other.height() / 2 || overlap >= self.height() / 2
    }

    /// `TBOX::intersection` (rect.h): the largest box contained in both.
    /// Returns an empty box when they do not overlap.
    pub fn intersection(&self, other: &GridBox) -> GridBox {
        GridBox {
            left: self.left.max(other.left),
            bottom: self.bottom.max(other.bottom),
            right: self.right.min(other.right),
            top: self.top.min(other.top),
        }
    }

    /// `TBOX::operator&=` (rect.h): the largest box inside both, in place.
    pub fn intersect_with(&mut self, other: &GridBox) {
        *self = self.intersection(other);
    }

    /// `TBOX::major_overlap` (rect.h:374): the boxes overlap by more than
    /// half of the smaller width and of the smaller height.
    pub fn major_overlap(&self, other: &GridBox) -> bool {
        let mut overlap = other.right.min(self.right) - other.left.max(self.left);
        overlap += overlap;
        if overlap < other.width().min(self.width()) {
            return false;
        }
        let mut overlap = other.top.min(self.top) - other.bottom.max(self.bottom);
        overlap += overlap;
        overlap >= other.height().min(self.height())
    }

    /// `TBOX::rotate` (rect.h:210): rotate both corners and rebuild the box. The
    /// result is not guaranteed to contain the original content; use
    /// `rotate_large` for that.
    pub fn rotate(&mut self, rotation: (f32, f32)) {
        let rot = |pt: (i32, i32)| -> (i32, i32) {
            (
                (pt.0 as f32 * rotation.0 - pt.1 as f32 * rotation.1) as i32,
                (pt.0 as f32 * rotation.1 + pt.1 as f32 * rotation.0) as i32,
            )
        };
        let a = rot((self.left, self.bottom));
        let b = rot((self.right, self.top));
        self.left = a.0.min(b.0);
        self.bottom = a.1.min(b.1);
        self.right = a.0.max(b.0);
        self.top = a.1.max(b.1);
    }

    /// `TBOX::rotate_large` (rect.cpp:69): grow the box to hold both the
    /// rotated image of the opposite corners and the plainly rotated box, so
    /// all the original content stays inside.
    pub fn rotate_large(&mut self, rotation: (f32, f32)) {
        let rot = |pt: (i32, i32)| -> (i32, i32) {
            (
                (pt.0 as f32 * rotation.0 - pt.1 as f32 * rotation.1) as i32,
                (pt.0 as f32 * rotation.1 + pt.1 as f32 * rotation.0) as i32,
            )
        };
        // The other diagonal's corners cover the widest extent.
        let top_left = rot((self.left, self.top));
        let bottom_right = rot((self.right, self.bottom));
        let box2 = GridBox {
            left: top_left.0.min(bottom_right.0),
            bottom: top_left.1.min(bottom_right.1),
            right: top_left.0.max(bottom_right.0),
            top: top_left.1.max(bottom_right.1),
        };
        self.rotate(rotation);
        *self = self.union(&box2);
    }

    /// `TBOX::pad` (rect.h:144): grow the box by (x, y) on every side.
    pub fn pad(&mut self, xpad: i32, ypad: i32) {
        self.left -= xpad;
        self.bottom -= ypad;
        self.right += xpad;
        self.top += ypad;
    }

    /// `TBOX::contains(point)`.
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x <= self.right && y >= self.bottom && y <= self.top
    }

    /// `TBOX::contains(box)` (rect.h:354): both corners are inside.
    pub fn contains_box(&self, other: &GridBox) -> bool {
        self.contains_point(other.left, other.bottom) && self.contains_point(other.right, other.top)
    }

    /// `TBOX::x_overlap`: the x ranges overlap.
    pub fn x_overlap(&self, other: &GridBox) -> bool {
        self.left < other.right && other.left < self.right
    }

    /// `TBOX::y_overlap`: the y ranges overlap.
    pub fn y_overlap(&self, other: &GridBox) -> bool {
        self.top > other.bottom && other.top > self.bottom
    }

    /// `TBOX::x_gap`: the signed horizontal gap (positive when `self` is left
    /// of the other, negative when they overlap).
    pub fn x_gap(&self, other: &GridBox) -> i32 {
        other.left.max(self.left) - other.right.min(self.right)
    }

    /// `TBOX::y_gap` (rect.h:245): the signed vertical gap — the higher of the
    /// two bottoms minus the lower of the two tops, so it is positive when the
    /// boxes are apart and negative when they overlap vertically. The C++ writes
    /// it symmetrically; an asymmetric `self.bottom - other.top` makes the gap
    /// to a neighbour *above* come out negative even when the two are far apart,
    /// which the flow-direction tests then read as vertical evidence.
    pub fn y_gap(&self, other: &GridBox) -> i32 {
        self.bottom.max(other.bottom) - self.top.min(other.top)
    }
}

/// `SortByBoxLeft` (bbgrid.h:366): left, right, bottom, top. Our boxes are
/// y-up, so the comparisons match the C++ directly.
fn sort_by_box_left(a: &GridBox, b: &GridBox) -> std::cmp::Ordering {
    a.left
        .cmp(&b.left)
        .then(a.right.cmp(&b.right))
        .then(a.bottom.cmp(&b.bottom))
        .then(a.top.cmp(&b.top))
}

/// `BlobGrid` (blobgrid.h) — `BBGrid<BLOBNBOX,…>`: a grid of blob indices.
#[derive(Clone, Debug)]
pub struct BlobGrid {
    pub base: GridBase,
    /// The registered boxes; indices into this are what the cells hold.
    boxes: Vec<GridBox>,
    /// The caller's id for each box (usually a blob index). Defaults to the
    /// insertion position, so position-based callers are unchanged.
    ids: Vec<usize>,
    /// One list of blob indices per cell, sorted by `SortByBoxLeft`.
    cells: Vec<Vec<usize>>,
}

impl BlobGrid {
    pub fn new(gridsize: i32, bleft: (i32, i32), tright: (i32, i32)) -> Self {
        let base = GridBase::new(gridsize, bleft, tright);
        let n = base.cell_count();
        BlobGrid {
            base,
            boxes: Vec::new(),
            ids: Vec::new(),
            cells: vec![Vec::new(); n],
        }
    }

    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    pub fn box_at(&self, idx: usize) -> GridBox {
        self.boxes[idx]
    }

    pub fn boxes(&self) -> &[GridBox] {
        &self.boxes
    }

    /// `BBGrid::Init` (bbgrid.h): rebuild the grid for new page bounds, keeping
    /// the registered boxes but emptying the cells.
    pub fn reinit(&mut self, bleft: (i32, i32), tright: (i32, i32)) {
        self.base = GridBase::new(self.base.gridsize, bleft, tright);
        self.cells = vec![Vec::new(); (self.base.gridwidth * self.base.gridheight).max(0) as usize];
    }

    /// `BBGrid::Clear`: empty the grid.
    ///
    /// The C++'s buckets hold pointers to blobs owned elsewhere, so clearing
    /// them and re-inserting the same blobs leaves the grid describing exactly
    /// those blobs. The port's cells hold indices into the grid's own arena
    /// instead, so the arena is emptied too: that is what keeps a cell's index
    /// equal to the caller's blob index across the clear-and-re-insert pattern
    /// the ports of `StrokeWidth` and `FindBlocks` use.
    pub fn clear_cells(&mut self) {
        for c in self.cells.iter_mut() {
            c.clear();
        }
        self.boxes.clear();
        self.ids.clear();
    }

    /// The caller's id for an insertion position.
    pub fn id_of(&self, pos: usize) -> usize {
        self.ids[pos]
    }

    /// The cell range `InsertBBox`/`RemoveBBox` walk for a box.
    fn cell_range(&self, b: &GridBox) -> (i32, i32, i32, i32) {
        let (sx, sy) = self.base.grid_coords(b.left, b.bottom);
        let (ex, ey) = self.base.grid_coords(b.right, b.top);
        (sx, sy, ex, ey)
    }

    /// `BBGrid::RemoveBBox` (bbgrid.h:558): detach a box from the grid's
    /// cells. The box stays in this grid's arena, so indices keep working.
    pub fn remove_from_cells(&mut self, idx: usize) {
        let b = self.boxes[idx];
        let (sx, sy, ex, ey) = self.cell_range(&b);
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                self.cells[ci].retain(|&v| v != idx);
            }
        }
    }

    /// `BBGrid::InsertBBox`: register `box` and put its index into the cells
    /// it covers — over the full range when a spread is on, otherwise only
    /// the bottom-left cell in that axis.
    ///
    /// The C++ `add_sorted(…, unique=true, …)` skips an entry already in the
    /// cell; we skip re-adding the same index.
    pub fn insert_box(&mut self, b: GridBox, h_spread: bool, v_spread: bool) -> usize {
        let id = self.boxes.len();
        self.insert_box_with_id(b, id, h_spread, v_spread)
    }

    /// `BBGrid::InsertBBox` with an explicit caller id (a blob index).
    pub fn insert_box_with_id(
        &mut self,
        b: GridBox,
        id: usize,
        h_spread: bool,
        v_spread: bool,
    ) -> usize {
        let idx = self.boxes.len();
        self.boxes.push(b);
        self.ids.push(id);
        let (sx, sy, mut ex, mut ey) = self.cell_range(&b);
        if !h_spread {
            ex = sx;
        }
        if !v_spread {
            ey = sy;
        }
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                let cell = &mut self.cells[ci];
                if cell.contains(&idx) {
                    continue;
                }
                let pos =
                    cell.partition_point(|&other| sort_by_box_left(&self.boxes[other], &b).is_lt());
                cell.insert(pos, idx);
            }
        }
        idx
    }

    /// Register `box` as index `idx` when the grid does not know it yet —
    /// the C++ `TabFind` inserts blobs into a grid that does not hold them.
    pub fn register_box(&mut self, idx: usize, boxed: GridBox) {
        // An inverted box marks a slot no blob has claimed yet. The blob lists
        // are not always in index order (FindLeadersAndMarkNoise appends the
        // small blobs to the medium ones), so a later index can arrive first.
        const UNCLAIMED: GridBox = GridBox { left: 1, bottom: 1, right: 0, top: 0 };
        while self.boxes.len() <= idx {
            let pos = self.boxes.len();
            self.boxes.push(UNCLAIMED);
            self.ids.push(pos);
        }
        if self.boxes[idx] == UNCLAIMED {
            self.boxes[idx] = boxed;
        }
    }

    /// `BBGrid::InsertBBox` for a box already registered here — the form
    /// `TabFind::InsertBlob` needs, where the blob index must be preserved.
    pub fn insert_registered(&mut self, idx: usize, h_spread: bool, v_spread: bool) {
        let b = self.boxes[idx];
        let (sx, sy, mut ex, mut ey) = self.cell_range(&b);
        if !h_spread {
            ex = sx;
        }
        if !v_spread {
            ey = sy;
        }
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                if self.cells[ci].contains(&idx) {
                    continue;
                }
                let pos = self.cells[ci]
                    .partition_point(|&other| sort_by_box_left(&self.boxes[other], &b).is_lt());
                self.cells[ci].insert(pos, idx);
            }
        }
    }

    /// `BBGrid::RemoveBBox` for a blob inserted with [`Self::insert_box_with_id`]:
    /// the callers hold blob ids, not arena positions, so every arena entry
    /// carrying `id` leaves the cells.
    pub fn remove_id_from_cells(&mut self, id: usize) {
        let hits: Vec<usize> = (0..self.ids.len()).filter(|&i| self.ids[i] == id).collect();
        for idx in hits {
            self.remove_from_cells(idx);
        }
    }

    /// `BlobGrid::InsertBlobList` (blobgrid.cpp:28): insert every box with
    /// x and y spreading. Returns the assigned indices.
    pub fn insert_blob_list(&mut self, boxes: &[GridBox]) -> Vec<usize> {
        boxes
            .iter()
            .map(|b| self.insert_box(*b, true, true))
            .collect()
    }

    /// `BBGrid::RemoveBBox`: drop `idx` from every cell it covers.
    pub fn remove_box(&mut self, idx: usize) {
        let b = self.boxes[idx];
        let (sx, sy, ex, ey) = self.cell_range(&b);
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                self.cells[ci].retain(|&v| v != idx);
            }
        }
    }

    /// The indices in one cell, in `SortByBoxLeft` order.
    pub fn cell(&self, gx: i32, gy: i32) -> &[usize] {
        &self.cells[self.base.cell_index(gx, gy)]
    }

    /// Every distinct blob index in the cells covering `rect` — the raw
    /// material for the C++ `GridSearch` neighbourhood queries.
    pub fn indices_in_rect(&self, rect: &GridBox) -> Vec<usize> {
        let (sx, sy, ex, ey) = self.cell_range(rect);
        let mut out: Vec<usize> = Vec::new();
        for gy in sy..=ey {
            for gx in sx..=ex {
                for &idx in self.cell(gx, gy) {
                    if !out.contains(&idx) {
                        out.push(idx);
                    }
                }
            }
        }
        out
    }
}

/// `GridSearch` (bbgrid.h:232) — the C++ grid iterator, ported for the two
/// patterns colfind's tab logic uses: the vertical (column) search and the
/// rectangular search.
///
/// The iteration state mirrors the C++ iterator, including its "cycled"
/// notion: a cell list is cycled once every element has been yielded (or
/// when the cell is empty), which is what drives the outer loops to step to
/// the next column/row.
pub struct GridSearch<'a> {
    grid: &'a BlobGrid,
    x_origin: i32,
    y_origin: i32,
    /// `max_radius_`: the last grid x of a rect search, or the radius bound
    /// of a radial search.
    max_radius: i32,
    /// `radius_`: the width of a vertical search in cells, or the current
    /// ring of a radial search.
    radius: i32,
    rad_index: i32,
    /// `rad_dir_`: the current side of the radial diamond.
    rad_dir: i32,
    rect: GridBox,
    x: i32,
    y: i32,
    unique_mode: bool,
    previous_return: Option<usize>,
    /// Snapshot of the current cell's blob indices (the C++ iterator over
    /// the cell list).
    cell: Vec<usize>,
    pos: usize,
    cycled: bool,
    returns: Vec<usize>,
}

impl<'a> GridSearch<'a> {
    pub fn new(grid: &'a BlobGrid) -> Self {
        GridSearch {
            grid,
            x_origin: 0,
            y_origin: 0,
            max_radius: 0,
            radius: 0,
            rad_index: 0,
            rad_dir: 0,
            rect: GridBox::empty(),
            x: 0,
            y: 0,
            unique_mode: false,
            previous_return: None,
            cell: Vec::new(),
            pos: 0,
            cycled: true,
            returns: Vec::new(),
        }
    }

    /// `SetUniqueMode`: return each blob at most once.
    pub fn set_unique_mode(&mut self, mode: bool) {
        self.unique_mode = mode;
    }

    /// `SetIterator`: point the iterator at cell (x, y) and mark the cycle
    /// point.
    fn set_iterator(&mut self) {
        self.cell = self.grid.cell(self.x, self.y).to_vec();
        self.pos = 0;
        self.cycled = self.cell.is_empty();
    }

    /// `CommonStart`.
    fn common_start(&mut self, x: i32, y: i32) {
        let (gx, gy) = self.grid.base.grid_coords(x, y);
        self.x_origin = gx;
        self.y_origin = gy;
        self.x = gx;
        self.y = gy;
        self.set_iterator();
        self.previous_return = None;
        self.returns.clear();
    }

    /// `CommonNext`: yield the current element and advance the cell iterator,
    /// marking it cycled after the last element.
    fn common_next(&mut self) -> Option<usize> {
        if self.cell.is_empty() {
            self.previous_return = None;
            return None;
        }
        let v = self.cell[self.pos];
        self.pos += 1;
        if self.pos >= self.cell.len() {
            self.pos = 0;
            self.cycled = true;
        }
        self.previous_return = Some(v);
        Some(v)
    }

    /// `CommonEnd`.
    fn common_end(&mut self) -> Option<usize> {
        self.previous_return = None;
        None
    }

    /// `StartVerticalSearch`: look up/down the strip [xmin, xmax] at y.
    pub fn start_vertical_search(&mut self, xmin: i32, xmax: i32, y: i32) {
        let gs = self.grid.base.gridsize;
        self.radius = (xmax - xmin + gs - 1) / gs;
        self.rad_index = 0;
        self.common_start(xmin, y);
    }

    /// `NextVerticalSearch`: the next blob in the strip, walking the row
    /// top-to-bottom or bottom-to-top; returns None at the grid edge.
    pub fn next_vertical_search(&mut self, top_to_bottom: bool) -> Option<usize> {
        loop {
            while self.cycled {
                self.rad_index += 1;
                if self.rad_index > self.radius {
                    if top_to_bottom {
                        self.y -= 1;
                    } else {
                        self.y += 1;
                    }
                    self.rad_index = 0;
                    if self.y < 0 || self.y >= self.grid.base.gridheight {
                        return self.common_end();
                    }
                }
                self.x = self.x_origin + self.rad_index;
                if self.x >= 0 && self.x < self.grid.base.gridwidth {
                    self.set_iterator();
                }
            }
            let r = self.common_next();
            let idx = r?;
            if !self.unique_mode {
                return Some(self.grid.id_of(idx));
            }
            if !self.returns.contains(&idx) {
                self.returns.push(idx);
                return Some(self.grid.id_of(idx));
            }
        }
    }

    /// `C_OUTLINE::chain_step` (coutln.cpp:43): the unit step of a chain
    /// direction, cycling every 4.
    fn chain_step(dir: i32) -> (i32, i32) {
        const STEP: [(i32, i32); 4] = [(-1, 0), (0, -1), (1, 0), (0, 1)];
        STEP[(dir % 4) as usize]
    }

    /// `StartRadSearch`: a diamond radius search around (x, y).
    pub fn start_rad_search(&mut self, x: i32, y: i32, max_radius: i32) {
        self.max_radius = max_radius;
        self.radius = 0;
        self.rad_index = 0;
        self.rad_dir = 3;
        self.common_start(x, y);
    }

    /// `NextRadSearch`: the next blob inside the diamond, or None when the
    /// maximum radius is reached.
    pub fn next_rad_search(&mut self) -> Option<usize> {
        loop {
            while self.cycled {
                self.rad_index += 1;
                if self.rad_index >= self.radius {
                    self.rad_dir += 1;
                    self.rad_index = 0;
                    if self.rad_dir >= 4 {
                        self.radius += 1;
                        if self.radius > self.max_radius {
                            return self.common_end();
                        }
                        self.rad_dir = 0;
                    }
                }
                let (sx, sy) = GridSearch::chain_step(self.rad_dir);
                let (nx, ny) = GridSearch::chain_step(self.rad_dir + 1);
                let k = self.radius - self.rad_index;
                let ox = sx * k + nx * self.rad_index;
                let oy = sy * k + ny * self.rad_index;
                self.x = self.x_origin + ox;
                self.y = self.y_origin + oy;
                if self.x >= 0
                    && self.x < self.grid.base.gridwidth
                    && self.y >= 0
                    && self.y < self.grid.base.gridheight
                {
                    self.set_iterator();
                }
            }
            let r = self.common_next();
            let idx = r?;
            if !self.unique_mode {
                return Some(self.grid.id_of(idx));
            }
            if !self.returns.contains(&idx) {
                self.returns.push(idx);
                return Some(self.grid.id_of(idx));
            }
        }
    }

    /// `StartSideSearch`: look sideways from (x, ymax) for boxes that
    /// vertically overlap [ymin, ymax]. The strip is doubled in height so
    /// boxes up to twice the size are still found.
    pub fn start_side_search(&mut self, x: i32, ymin: i32, ymax: i32) {
        let gs = self.grid.base.gridsize;
        self.radius = ((ymax - ymin) * 2 + gs - 1) / gs;
        self.rad_index = 0;
        self.common_start(x, ymax);
    }

    /// `NextSideSearch`: the next blob, walking down the current column and
    /// then stepping the column left (right_to_left) or right; None at the
    /// grid edge.
    pub fn next_side_search(&mut self, right_to_left: bool) -> Option<usize> {
        loop {
            while self.cycled {
                self.rad_index += 1;
                if self.rad_index > self.radius {
                    if right_to_left {
                        self.x -= 1;
                    } else {
                        self.x += 1;
                    }
                    self.rad_index = 0;
                    if self.x < 0 || self.x >= self.grid.base.gridwidth {
                        return self.common_end();
                    }
                }
                self.y = self.y_origin - self.rad_index;
                if self.y >= 0 && self.y < self.grid.base.gridheight {
                    self.set_iterator();
                }
            }
            let r = self.common_next();
            let idx = r?;
            if !self.unique_mode {
                return Some(self.grid.id_of(idx));
            }
            if !self.returns.contains(&idx) {
                self.returns.push(idx);
                return Some(self.grid.id_of(idx));
            }
        }
    }

    /// `StartRectSearch`: overlap search inside `rect`, left to right and
    /// top to bottom.
    pub fn start_rect_search(&mut self, rect: &GridBox) {
        self.rect = *rect;
        self.common_start(rect.left, rect.top);
        let (mx, my) = self.grid.base.grid_coords(rect.right, rect.bottom);
        self.max_radius = mx;
        self.y_origin = my;
    }

    /// `NextRectSearch`: the next blob overlapping the rect, or None.
    pub fn next_rect_search(&mut self) -> Option<usize> {
        loop {
            while self.cycled {
                self.x += 1;
                if self.x > self.max_radius {
                    self.y -= 1;
                    self.x = self.x_origin;
                    if self.y < self.y_origin {
                        return self.common_end();
                    }
                }
                self.set_iterator();
            }
            let r = self.common_next();
            let idx = r?;
            // Only elements actually overlapping the rect are returned.
            if !self.rect.overlaps(&self.grid.box_at(idx)) {
                continue;
            }
            if !self.unique_mode {
                return Some(self.grid.id_of(idx));
            }
            if !self.returns.contains(&idx) {
                self.returns.push(idx);
                return Some(self.grid.id_of(idx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------------
    // Upstream `unittest/rect_test.cc` (`TBOXTest`), ported against `GridBox`.
    //
    // The port has no `TBOX` type — `GridBox` is its equivalent. Only the
    // *boolean* overlap cases are ported: the upstream `*Fraction` cases
    // exercise `overlap_fraction` / `x_overlap_fraction` / `y_overlap_fraction`,
    // which the port has no counterpart for and no ported algorithm calls (the
    // C++ uses them in `equationdetect.cpp` and the legacy `werd.cpp`, neither
    // of which is ported), so porting them would add dead code.
    //
    // The `major_*` cases are ported as *differential* tests: the C++ formula
    // is transcribed next to the port's implementation, and the two are swept
    // against each other over a small box of widths and offsets. That catches a
    // divergence in the half-vs-double rounding, which hand-written cases miss.
    // ---------------------------------------------------------------------

    fn gb(left: i32, bottom: i32, right: i32, top: i32) -> GridBox {
        GridBox {
            left,
            bottom,
            right,
            top,
        }
    }

    /// `TEST_F(TBOXTest, OverlapInside)`.
    #[test]
    fn upstream_overlap_inside() {
        let a = gb(10, 10, 20, 20);
        let b = gb(11, 11, 12, 12);
        assert!(a.overlaps(&b));
        assert!(b.overlaps(&a));
    }

    /// `TEST_F(TBOXTest, OverlapBoolCorners)`.
    #[test]
    fn upstream_overlap_bool_corners() {
        let mid = gb(10, 10, 30, 30);
        let bottom_left = gb(5, 5, 15, 15);
        let top_left = gb(5, 25, 15, 35);
        assert!(mid.overlaps(&bottom_left));
        assert!(bottom_left.overlaps(&mid));
        assert!(mid.overlaps(&top_left));
        assert!(top_left.overlaps(&mid));
    }

    /// `TEST_F(TBOXTest, OverlapBoolSides)`.
    #[test]
    fn upstream_overlap_bool_sides() {
        let mid = gb(10, 10, 30, 30);
        let left = gb(5, 15, 15, 25);
        let bottom = gb(15, 5, 25, 15);
        assert!(mid.overlaps(&left));
        assert!(left.overlaps(&mid));
        assert!(mid.overlaps(&bottom));
        assert!(bottom.overlaps(&mid));
    }

    /// `TEST_F(TBOXTest, OverlapBoolSpan)`.
    #[test]
    fn upstream_overlap_bool_span() {
        let mid = gb(10, 10, 30, 30);
        let vertical = gb(15, 5, 25, 35);
        let horizontal = gb(5, 15, 35, 25);
        assert!(mid.overlaps(&vertical));
        assert!(vertical.overlaps(&mid));
        assert!(mid.overlaps(&horizontal));
        assert!(horizontal.overlaps(&mid));
    }

    /// `TEST_F(TBOXTest, OverlapOutsideTests)`.
    #[test]
    fn upstream_overlap_outside() {
        let mid = gb(10, 10, 30, 30);
        let left = gb(0, 15, 5, 25);
        assert!(!mid.overlaps(&left));
        assert!(!left.overlaps(&mid));
    }

    /// `TBOX::major_x_overlap` (rect.h:419) as the C++ writes it: the shared
    /// length is counted down from `box.width()` by whatever part of `this`
    /// hangs outside `box`, then compared against *integer halves*.
    fn cpp_major_x_overlap(a: &GridBox, b: &GridBox) -> bool {
        let mut overlap = b.width();
        if a.left > b.left {
            overlap -= a.left - b.left;
        }
        if a.right < b.right {
            overlap -= b.right - a.right;
        }
        overlap >= b.width() / 2 || overlap >= a.width() / 2
    }

    /// `TBOX::major_y_overlap` (rect.h:445), the same shape on the y axis.
    fn cpp_major_y_overlap(a: &GridBox, b: &GridBox) -> bool {
        let mut overlap = b.height();
        if a.bottom > b.bottom {
            overlap -= a.bottom - b.bottom;
        }
        if a.top < b.top {
            overlap -= b.top - a.top;
        }
        overlap >= b.height() / 2 || overlap >= a.height() / 2
    }

    /// `TBOX::major_overlap` (rect.h:374): double the overlap on each axis and
    /// require the smaller dimension.
    fn cpp_major_overlap(a: &GridBox, b: &GridBox) -> bool {
        let mut overlap = b.right.min(a.right) - b.left.max(a.left);
        overlap += overlap;
        if overlap < b.width().min(a.width()) {
            return false;
        }
        let mut overlap = b.top.min(a.top) - b.bottom.max(a.bottom);
        overlap += overlap;
        overlap >= b.height().min(a.height())
    }

    /// The port's `major_x_overlap` / `major_y_overlap` must agree with the C++
    /// formula on every combination of widths and offsets here — including odd
    /// widths, where the half-vs-double forms can differ.
    #[test]
    fn major_x_and_y_overlap_agree_with_the_cpp_formula() {
        for a_left in 0..6 {
            for a_w in 1..7 {
                for b_left in 0..6 {
                    for b_w in 1..7 {
                        let a = gb(a_left, a_left, a_left + a_w, a_left + a_w);
                        let b = gb(b_left, b_left, b_left + b_w, b_left + b_w);
                        assert_eq!(
                            a.major_x_overlap(&b),
                            cpp_major_x_overlap(&a, &b),
                            "major_x: a({a_left}w{a_w}) b({b_left}w{b_w})"
                        );
                        assert_eq!(
                            a.major_y_overlap(&b),
                            cpp_major_y_overlap(&a, &b),
                            "major_y: a({a_left}w{a_w}) b({b_left}w{b_w})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn major_overlap_agrees_with_the_cpp_formula() {
        for a_left in 0..6 {
            for a_w in 1..7 {
                for b_left in 0..6 {
                    for b_w in 1..7 {
                        let a = gb(a_left, a_left, a_left + a_w, a_left + a_w);
                        let b = gb(b_left, b_left, b_left + b_w, b_left + b_w);
                        assert_eq!(
                            a.major_overlap(&b),
                            cpp_major_overlap(&a, &b),
                            "major: a({a_left}w{a_w}) b({b_left}w{b_w})"
                        );
                    }
                }
            }
        }
    }

    /// `TBOX::intersection` (rect.cpp:84): empty when the boxes miss, else the
    /// largest shared box.
    #[test]
    fn intersection_matches_the_cpp() {
        let a = gb(0, 0, 10, 10);
        let b = gb(5, 5, 20, 20);
        let i = a.intersection(&b);
        assert_eq!((i.left, i.bottom, i.right, i.top), (5, 5, 10, 10));
        let far = gb(50, 50, 60, 60);
        let empty = a.intersection(&far);
        assert!(empty.left >= empty.right || empty.bottom >= empty.top);
    }

    /// `TBOX::x_overlap` / `y_overlap` (rect.h:409/431) and the signed gaps.
    #[test]
    fn overlap_and_gaps_match_the_cpp() {
        let a = gb(10, 10, 20, 20);
        let b = gb(15, 15, 25, 25);
        assert!(a.x_overlap(&b) && a.y_overlap(&b));
        assert!(a.x_gap(&b) < 0, "gap is negative while the ranges overlap");
        let right = gb(30, 10, 40, 20);
        assert!(!a.x_overlap(&right));
        assert_eq!(a.x_gap(&right), 10);
    }

    #[test]
    fn grid_geometry_matches_the_cpp_rounding() {
        // 0..1000 with 100-pixel cells → 10x5.
        let base = GridBase::new(100, (0, 0), (1000, 500));
        assert_eq!((base.gridwidth, base.gridheight), (10, 5));
        assert_eq!(base.cell_count(), 50);
        // Rounding up: 1001 pixels still needs 11 cells.
        let base = GridBase::new(100, (0, 0), (1001, 1));
        assert_eq!(base.gridwidth, 11);
        // Zero gridsize is forced to 1 (bbgrid.cpp:45).
        let base = GridBase::new(0, (0, 0), (5, 5));
        assert_eq!(base.gridsize, 1);
    }

    #[test]
    fn grid_coords_clip_into_the_grid() {
        let base = GridBase::new(100, (0, 0), (1000, 500));
        assert_eq!(base.grid_coords(0, 0), (0, 0));
        assert_eq!(base.grid_coords(250, 250), (2, 2));
        assert_eq!(base.grid_coords(-50, -50), (0, 0)); // clipped
        assert_eq!(base.grid_coords(99_999, 99_999), (9, 4)); // clipped
    }

    #[test]
    fn insert_spreads_over_covered_cells_only_when_asked() {
        let mut grid = BlobGrid::new(100, (0, 0), (1000, 500));
        // A box spanning cells x=1..2, y=1.
        let b = GridBox {
            left: 150,
            bottom: 150,
            right: 250,
            top: 199,
        };
        let idx = grid.insert_box(b, true, true);
        assert_eq!(grid.cell(1, 1), &[idx]);
        assert_eq!(grid.cell(2, 1), &[idx]);
        assert!(grid.cell(3, 1).is_empty());

        // Without spreading it lands only in its bottom-left cell.
        let mut grid2 = BlobGrid::new(100, (0, 0), (1000, 500));
        let idx2 = grid2.insert_box(b, false, false);
        assert_eq!(grid2.cell(1, 1), &[idx2]);
        assert!(grid2.cell(2, 1).is_empty());
    }

    #[test]
    fn cells_are_sorted_by_box_left() {
        let mut grid = BlobGrid::new(100, (0, 0), (1000, 500));
        // Same cell, inserted right-to-left.
        let right = GridBox {
            left: 60,
            bottom: 10,
            right: 90,
            top: 40,
        };
        let left = GridBox {
            left: 10,
            bottom: 10,
            right: 40,
            top: 40,
        };
        let i_right = grid.insert_box(right, false, false);
        let i_left = grid.insert_box(left, false, false);
        assert_eq!(grid.cell(0, 0), &[i_left, i_right]);
        // Ties break on right, then bottom, then top.
        let wide = GridBox {
            left: 10,
            bottom: 10,
            right: 50,
            top: 40,
        };
        let i_wide = grid.insert_box(wide, false, false);
        assert_eq!(grid.cell(0, 0), &[i_left, i_wide, i_right]);
    }

    #[test]
    fn remove_and_clear_work() {
        let mut grid = BlobGrid::new(100, (0, 0), (1000, 500));
        let a = GridBox {
            left: 10,
            bottom: 10,
            right: 60,
            top: 60,
        };
        let b = GridBox {
            left: 40,
            bottom: 40,
            right: 90,
            top: 90,
        };
        let ia = grid.insert_box(a, true, true);
        let ib = grid.insert_box(b, true, true);
        // 10,10..60,60 covers cells (0,0) and (0/1,0/1) partially: both cells.
        assert!(grid.cell(0, 0).contains(&ia));
        grid.remove_box(ia);
        assert!(!grid.indices_in_rect(&a).contains(&ia));
        assert!(grid.indices_in_rect(&a).contains(&ib));
        grid.clear_cells();
        assert!(grid.cell(0, 0).is_empty(), "cells empty after Clear");
        // The port's cells index the grid's own arena, so Clear empties the
        // arena as well: that is what keeps a cell's index equal to the
        // caller's blob index across the clear-and-re-insert pattern the
        // textord passes use. (The C++ can keep its objects, which it does not
        // own.)
        assert_eq!(grid.len(), 0, "the arena is emptied as well");
    }

    #[test]
    fn phototest_blobs_fill_the_grid() {
        use crate::ccmain::thresholder::threshold_to_pix;
        use crate::pix::raw::RawPix;
        use crate::textord::tordmain::blobs_from_pix;

        let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/images/phototest.png");
        if !png.exists() {
            eprintln!("skip: fixture missing");
            return;
        }
        let img = image::open(&png).unwrap();
        let raw = RawPix::from_dynamic(&img);
        let bin = threshold_to_pix(&raw);
        let blobs = blobs_from_pix(&bin);
        let boxes: Vec<GridBox> = blobs
            .iter()
            .map(|b| GridBox::from_blob(&b.bbox, bin.height))
            .collect();
        assert_eq!(boxes.len(), 38);

        // 20-pixel cells over the page.
        let mut grid = BlobGrid::new(20, (0, 0), (bin.width, bin.height));
        let idxs = grid.insert_blob_list(&boxes);
        assert_eq!(idxs.len(), 38);
        // Every blob is reachable through its own box.
        for (i, b) in boxes.iter().enumerate() {
            assert!(
                grid.indices_in_rect(b).contains(&i),
                "blob {i} must be found in its own rect"
            );
        }
        // y-up conversion: phototest's single line sits at top-down y=50..95,
        // i.e. y-up 45..90 in a 140-tall page.
        let min_bottom = boxes.iter().map(|b| b.bottom).min().unwrap();
        let max_top = boxes.iter().map(|b| b.top).max().unwrap();
        assert_eq!((min_bottom, max_top), (45, 90));
    }

    // ---- GridSearch ------------------------------------------------------

    fn search_fixture() -> (BlobGrid, usize, usize) {
        let mut grid = BlobGrid::new(100, (0, 0), (500, 300));
        // A in cell (0,0), B in cell (1,0).
        let a = grid.insert_box(
            GridBox {
                left: 10,
                bottom: 10,
                right: 30,
                top: 30,
            },
            false,
            false,
        );
        let b = grid.insert_box(
            GridBox {
                left: 110,
                bottom: 10,
                right: 130,
                top: 30,
            },
            false,
            false,
        );
        (grid, a, b)
    }

    #[test]
    fn vertical_search_walks_the_strip_columns() {
        let (grid, a, b) = search_fixture();
        let mut s = GridSearch::new(&grid);
        // Strip of two cells (radius 1) at row 0.
        s.start_vertical_search(0, 100, 20);
        let hits: Vec<usize> = std::iter::from_fn(|| s.next_vertical_search(true)).collect();
        assert_eq!(hits, vec![a, b]);
    }

    #[test]
    fn vertical_search_stops_at_the_grid_edge() {
        let (grid, a, _b) = search_fixture();
        let mut s = GridSearch::new(&grid);
        // Single-column strip (radius 0) in row 0, searching downward: the
        // next row is empty and then out of range.
        s.start_vertical_search(20, 20, 20);
        assert_eq!(s.next_vertical_search(true), Some(a));
        assert_eq!(s.next_vertical_search(true), None);
    }

    #[test]
    fn rect_search_only_returns_overlapping_blobs() {
        let (grid, a, _b) = search_fixture();
        let mut s = GridSearch::new(&grid);
        let rect = GridBox {
            left: 0,
            bottom: 0,
            right: 50,
            top: 50,
        };
        s.start_rect_search(&rect);
        let hits: Vec<usize> = std::iter::from_fn(|| s.next_rect_search()).collect();
        assert_eq!(hits, vec![a], "B does not overlap the rect");
    }

    #[test]
    fn unique_mode_dedups_boxes_inserted_with_spreading() {
        let mut grid = BlobGrid::new(100, (0, 0), (500, 300));
        // A wide box spanning cells (0,0), (1,0) and (2,0).
        let wide = grid.insert_box(
            GridBox {
                left: 10,
                bottom: 10,
                right: 250,
                top: 30,
            },
            true,
            true,
        );
        let mut s = GridSearch::new(&grid);
        s.start_vertical_search(0, 200, 20);
        let raw: Vec<usize> = std::iter::from_fn(|| s.next_vertical_search(true)).collect();
        assert!(
            raw.len() > 1,
            "spread insertion yields the box per cell: {raw:?}"
        );

        let mut s2 = GridSearch::new(&grid);
        s2.set_unique_mode(true);
        s2.start_vertical_search(0, 200, 20);
        let uniq: Vec<usize> = std::iter::from_fn(|| s2.next_vertical_search(true)).collect();
        assert_eq!(uniq, vec![wide]);
    }

    /// Searches return the caller's id, not the insertion position — the
    /// leader/stroke-width grids register sparse blob indices.
    #[test]
    fn explicit_ids_are_returned_by_searches() {
        let mut grid = BlobGrid::new(10, (0, 0), (200, 200));
        grid.insert_box_with_id(gb(10, 10, 20, 20), 7, true, true);
        grid.insert_box_with_id(gb(30, 10, 40, 20), 3, true, true);
        let mut s = GridSearch::new(&grid);
        s.set_unique_mode(true);
        s.start_rect_search(&gb(0, 0, 100, 100));
        let ids: Vec<usize> = std::iter::from_fn(|| s.next_rect_search()).collect();
        assert_eq!(ids, vec![7, 3]);
    }
}
