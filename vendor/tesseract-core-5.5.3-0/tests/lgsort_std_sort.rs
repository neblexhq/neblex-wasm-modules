//! `lgsort` against the real thing.
//!
//! The C++ sorts its blob lists by moving them into an array of pointers and calling
//! `std::sort` (`ELIST::sort`, elst.h:1031-1059). `blob_x_order` (makerow.cpp:2540-2550)
//! returns 0 for equal rotated lefts, so the order the ties come out in is libstdc++'s,
//! not the input's — and the port's vertical PSM 5 layout depends on it.
//!
//! `tests/fixtures/lgsort-cases.txt` holds permutations produced by the real `std::sort`
//! (generated once against a libstdc++ probe when the fixture was captured; the
//! generator script was not kept): each case lists the keys in and the resulting
//! `key:index` order out, with lots of ties. `lgsort::sort_by` has to reproduce every one
//! of them, which pins the transcription to libstdc++ rather than to a stable sort.

use tesseract_core::textord::lgsort;

fn fixture() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/lgsort-cases.txt"
    ))
    .expect("lgsort-cases.txt")
}

#[test]
fn matches_std_sort_on_every_case() {
    let text = fixture();
    let mut cases = 0;
    let mut lines = text.lines();
    while let Some(header) = lines.next() {
        let header = header.trim();
        if header.is_empty() {
            continue;
        }
        let mut parts = header.split_whitespace();
        assert_eq!(parts.next(), Some("CASE"));
        let _case: usize = parts.next().unwrap().parse().unwrap();
        let n: usize = parts
            .next()
            .unwrap()
            .trim_start_matches("n=")
            .parse()
            .unwrap();

        let keys: Vec<i32> = lines
            .next()
            .expect("IN line")
            .trim_start_matches("IN")
            .split_whitespace()
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(keys.len(), n, "input length");

        let want: Vec<(i32, usize)> = lines
            .next()
            .expect("OUT line")
            .trim_start_matches("OUT")
            .split_whitespace()
            .map(|tok| {
                let (k, i) = tok.split_once(':').expect("key:index");
                (k.parse().unwrap(), i.parse().unwrap())
            })
            .collect();
        assert_eq!(want.len(), n, "output length");

        // Same shape as the C++: sort keyed on the key alone, so ties are the
        // algorithm's business.
        let mut items: Vec<(i32, usize)> = keys.iter().copied().zip(0..n).collect();
        lgsort::sort_by(&mut items, |a, b| a.0 < b.0);

        assert_eq!(items, want, "case {_case} (n={n})");
        cases += 1;
    }
    assert!(cases >= 8, "expected several cases, got {cases}");
}
