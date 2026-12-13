//! `BOX` / `BOXA` ports (leptonica rectangles: x, y, w, h; all i32).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Box {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Box {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Box { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w - 1
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h - 1
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x <= self.right() && y <= self.bottom()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Boxa {
    pub boxes: Vec<Box>,
}

impl Boxa {
    pub fn new() -> Self {
        Boxa { boxes: Vec::new() }
    }
    /// `boxaAddBox` with L_COPY.
    pub fn push(&mut self, b: Box) {
        self.boxes.push(b);
    }
    pub fn count(&self) -> usize {
        self.boxes.len()
    }
    /// `boxaGetBox` — clamped index like boxaGetBox (returns None if out).
    pub fn get(&self, i: usize) -> Option<Box> {
        self.boxes.get(i).copied()
    }
    /// `boxaJoin`: append all boxes of other (copy semantics).
    pub fn join(&mut self, other: &Boxa) {
        self.boxes.extend_from_slice(&other.boxes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry() {
        let b = Box::new(10, 20, 5, 8);
        assert_eq!((b.right(), b.bottom()), (14, 27));
        assert!(b.contains(14, 27));
        assert!(!b.contains(15, 27));
    }

    #[test]
    fn join_appends() {
        let mut a = Boxa::new();
        a.push(Box::new(0, 0, 1, 1));
        let mut c = Boxa::new();
        c.push(Box::new(1, 1, 1, 1));
        a.join(&c);
        assert_eq!(a.count(), 2);
    }
}
