//! The ccstruct layer against the C++ oracle's own values.
//!
//! `tools/probe.sh` compiles `tools/probe/m3_probe.cpp` against the vendored
//! sources and prints values from the reference implementation; the output is
//! committed as `tests/fixtures/ccstruct-probe.txt`. This test recomputes the
//! quantities the port implements and compares them with those numbers, so the
//! port answers to the C++ rather than to our own reading of it.
//!
//! The probe also prints the ICOORD cross and dot products, which the port keeps
//! as plain tuples rather than a type, so those lines are not asserted here.

use std::path::Path;

use tesseract_core::ccstruct::dir::Dir128;
use tesseract_core::textord::blobgrid::GridBox;

fn golden() -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ccstruct-probe.txt");
    std::fs::read_to_string(&path).expect("run tools/probe.sh to write the golden")
}

/// The value the probe printed after `key`, e.g. `value("x_gap a,left")` -> 5.
fn value(golden: &str, key: &str) -> i32 {
    let prefix = format!("{key} ");
    golden
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("the golden has no line for {key}"))
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("the golden line for {key} is not a number: {e}"))
}

/// `TBOX::x_gap`/`y_gap` are the symmetric gaps the port implements.
#[test]
fn the_box_gaps_are_the_cpp_ones() {
    let g = golden();
    let a = GridBox {
        left: 0,
        bottom: 0,
        right: 10,
        top: 10,
    };
    let left = GridBox {
        left: -20,
        bottom: 0,
        right: -5,
        top: 10,
    };
    let right = GridBox {
        left: 15,
        bottom: 0,
        right: 25,
        top: 10,
    };
    let above = GridBox {
        left: 0,
        bottom: 20,
        right: 10,
        top: 30,
    };
    let below = GridBox {
        left: 0,
        bottom: -30,
        right: 10,
        top: -20,
    };
    let on_top = GridBox {
        left: 2,
        bottom: 5,
        right: 8,
        top: 15,
    };

    assert_eq!(a.x_gap(&left), value(&g, "x_gap a,left"));
    assert_eq!(a.x_gap(&right), value(&g, "x_gap a,right"));
    assert_eq!(
        a.x_gap(&on_top),
        value(&g, "x_gap a,on_top"),
        "overlapping in x"
    );
    assert_eq!(a.y_gap(&above), value(&g, "y_gap a,above"));
    assert_eq!(a.y_gap(&below), value(&g, "y_gap a,below"));
    assert_eq!(
        a.y_gap(&on_top),
        value(&g, "y_gap a,on_top"),
        "overlapping in y"
    );
    assert_eq!(left.x_gap(&right), value(&g, "x_gap left,right"));
}

/// The direction a vector quantises to, which the outline rotation depends on.
#[test]
fn the_direction_quantisation_is_the_cpp_one() {
    let g = golden();
    // The four cardinals.
    for (key, vector) in [
        ("right", (1.0, 0.0)),
        ("up", (0.0, 1.0)),
        ("left", (-1.0, 0.0)),
        ("down", (0.0, -1.0)),
    ] {
        assert_eq!(
            i32::from(Dir128::from_fcoord(vector.0, vector.1).get_dir()),
            value(&g, &format!("dir128 {key}")),
            "{key} quantises as the C++ quantises it"
        );
    }
    // And four slanted vectors, where a whole quarter turn is not the answer.
    for (i, vector) in [
        (0, (3.0, 4.0)),
        (1, (-3.0, 4.0)),
        (2, (1.0, 1.0)),
        (3, (1.0, -7.0)),
    ] {
        assert_eq!(
            i32::from(Dir128::from_fcoord(vector.0, vector.1).get_dir()),
            value(&g, &format!("dir128 slant {i}")),
            "slant {i} {vector:?} quantises as the C++ quantises it"
        );
    }
}

/// A chain code reads back as the direction it stands for, which is the round
/// trip the outline steps rely on. The probe's line reads
/// `chain 0 -> dir 0, back 0`, so both numbers are checked.
#[test]
fn the_chain_code_round_trip_is_the_cpp_one() {
    let g = golden();
    for code in 0..4i8 {
        let line = g
            .lines()
            .find(|l| l.starts_with(&format!("chain {code} -> dir ")))
            .unwrap_or_else(|| panic!("the golden has no chain line for {code}"));
        let rest = line
            .split(" -> dir ")
            .nth(1)
            .expect("the direction follows the arrow");
        let mut parts = rest.split(',').map(str::trim);
        let dir: i32 = parts
            .next()
            .expect("a value before the comma")
            .parse()
            .expect("the direction is a number");
        let back: i32 = parts
            .next()
            .and_then(|p| p.strip_prefix("back "))
            .expect("the back value follows the comma")
            .parse()
            .expect("the back value is a number");
        let ours = Dir128::from_i16(i16::from(code) << 5);
        assert_eq!(i32::from(ours.get_dir()), dir, "chain code {code}");
        assert_eq!(i32::from(ours.chain_code()), back, "and it reads back");
        assert_eq!(back, i32::from(code), "the C++ reads the code back too");
    }
}
