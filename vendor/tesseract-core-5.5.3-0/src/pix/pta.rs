//! `PTA` ports: growable point arrays. textord uses the float variant
//! (`ptaAddPt`) for projection profiles / boundaries and `ptaCreate`d int
//! arrays for bin histograms.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pta {
    pub x: Vec<f32>,
    pub y: Vec<f32>,
}

impl Pta {
    pub fn new() -> Self {
        Pta {
            x: Vec::new(),
            y: Vec::new(),
        }
    }
    /// `ptaAddPt(pta, x, y)`.
    pub fn add(&mut self, x: f32, y: f32) {
        self.x.push(x);
        self.y.push(y);
    }
    pub fn count(&self) -> usize {
        self.x.len()
    }
    /// `ptaGetPt`.
    pub fn get(&self, i: usize) -> Option<(f32, f32)> {
        if i < self.x.len() {
            Some((self.x[i], self.y[i]))
        } else {
            None
        }
    }
    /// `ptaRemovePt(i)`.
    pub fn remove(&mut self, i: usize) {
        if i < self.x.len() {
            self.x.remove(i);
            self.y.remove(i);
        }
    }
    /// `ptaJoin`.
    pub fn join(&mut self, other: &Pta) {
        self.x.extend_from_slice(&other.x);
        self.y.extend_from_slice(&other.y);
    }
}

/// int array variant (`ptaGetIPt` on an all-integer PTA).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PtaI {
    pub x: Vec<i32>,
    pub y: Vec<i32>,
}

impl PtaI {
    pub fn add(&mut self, x: i32, y: i32) {
        self.x.push(x);
        self.y.push(y);
    }
    pub fn get(&self, i: usize) -> Option<(i32, i32)> {
        if i < self.x.len() {
            Some((self.x[i], self.y[i]))
        } else {
            None
        }
    }
    pub fn count(&self) -> usize {
        self.x.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_get_remove_join() {
        let mut p = Pta::new();
        p.add(1.0, 2.0);
        p.add(3.0, 4.0);
        assert_eq!(p.get(1), Some((3.0, 4.0)));
        assert_eq!(p.get(2), None);
        p.remove(0);
        assert_eq!(p.get(0), Some((3.0, 4.0)));
        let mut q = Pta::new();
        q.join(&p);
        assert_eq!(q.count(), 1);
    }
}
