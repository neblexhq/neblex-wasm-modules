// Bit-level replay of the OSD static classifier probe.
//
// `tools/probe-osd-ratings.sh` builds a throwaway binary against the oracle's
// libtesseract.a, feeds it the same rectilinear chain-code outlines used here,
// and dumps (as raw float bits) the polygonal approximation, the normalised
// polygon, fx_info, every CN feature and the BLOB_CHOICE ratings for all four
// OSD orientations. This test replays the chain codes through the port and
// compares every value exactly.
//
// The model and fixture are optional: when either is absent the test skips,
// matching the repository's runtime-model convention.

use tesseract_core::ccstruct::coutln::{CBlob, COutline, step_delta};
use tesseract_core::ccutil::tessdatamanager::TessdataManager;
use tesseract_core::classify::blobs::{FCoord, TBlob};
use tesseract_core::classify::intfx;
use tesseract_core::classify::load_static_classifier;
use tesseract_core::classify::params::ClassifyParams;
use tesseract_core::textord::blobgrid::GridBox;

#[derive(Debug, Default)]
struct Case {
    name: String,
    orientation: i32,
    start: (i32, i32),
    codes: Vec<i8>,
    norm: [f32; 6],
    poly: Vec<(i32, i32)>,
    nbox: [i32; 4],
    npoly: Vec<(i32, i32)>,
    fx: [i32; 10],
    features: Vec<(i32, i32, i32)>,
    choices: Vec<(i32, u32, u32, i32)>,
}

fn model_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.oracle/tessdata/osd.traineddata")
}

fn fixture_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/osd-ratings.txt")
}

fn hex_bits(s: &str) -> u32 {
    u32::from_str_radix(s, 16).expect("hex bits")
}

fn bits_f32(s: &str) -> f32 {
    f32::from_bits(hex_bits(s))
}

fn parse_cases(text: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(tag) = it.next() else { continue };
        match tag {
            "case" => {
                if let Some(c) = cur.take() {
                    cases.push(c);
                }
                cur = Some(Case {
                    name: it.next().unwrap().to_string(),
                    orientation: it.next().unwrap().parse().unwrap(),
                    ..Default::default()
                });
            }
            "chain" => {
                let c = cur.as_mut().unwrap();
                c.start = (
                    it.next().unwrap().parse().unwrap(),
                    it.next().unwrap().parse().unwrap(),
                );
                let n: usize = it.next().unwrap().parse().unwrap();
                c.codes = (0..n)
                    .map(|_| it.next().unwrap().parse().unwrap())
                    .collect();
            }
            "norm" => {
                let c = cur.as_mut().unwrap();
                for i in 0..6 {
                    c.norm[i] = bits_f32(it.next().unwrap());
                }
            }
            "poly" => {
                let c = cur.as_mut().unwrap();
                c.poly.push((
                    it.next().unwrap().parse().unwrap(),
                    it.next().unwrap().parse().unwrap(),
                ));
            }
            "nbox" => {
                let c = cur.as_mut().unwrap();
                for i in 0..4 {
                    c.nbox[i] = it.next().unwrap().parse().unwrap();
                }
            }
            "npoly" => {
                let c = cur.as_mut().unwrap();
                c.npoly.push((
                    it.next().unwrap().parse().unwrap(),
                    it.next().unwrap().parse().unwrap(),
                ));
            }
            "fx" => {
                let c = cur.as_mut().unwrap();
                for i in 0..10 {
                    c.fx[i] = it.next().unwrap().parse().unwrap();
                }
            }
            "feature" => {
                let c = cur.as_mut().unwrap();
                c.features.push((
                    it.next().unwrap().parse().unwrap(),
                    it.next().unwrap().parse().unwrap(),
                    it.next().unwrap().parse().unwrap(),
                ));
            }
            "choice" => {
                let c = cur.as_mut().unwrap();
                c.choices.push((
                    it.next().unwrap().parse().unwrap(),
                    hex_bits(it.next().unwrap()),
                    hex_bits(it.next().unwrap()),
                    it.next().unwrap().parse().unwrap(),
                ));
            }
            "end" => {
                // Case already complete; wait for the next "case".
            }
            _ => {}
        }
    }
    if let Some(c) = cur {
        cases.push(c);
    }
    cases
}

fn outline_from(case: &Case) -> COutline {
    let mut pos = case.start;
    let mut bbox = GridBox {
        left: pos.0,
        bottom: pos.1,
        right: pos.0,
        top: pos.1,
    };
    for &code in &case.codes {
        let (dx, dy) = step_delta(code);
        pos.0 += dx;
        pos.1 += dy;
        bbox.left = bbox.left.min(pos.0);
        bbox.right = bbox.right.max(pos.0);
        bbox.bottom = bbox.bottom.min(pos.1);
        bbox.top = bbox.top.max(pos.1);
    }
    assert_eq!(pos, case.start, "{} chain must close", case.name);
    COutline::new(case.start, bbox, case.codes.clone())
}

fn polygons(blob: &TBlob) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    for line in &blob.outlines {
        for p in &line.loop_ {
            out.push((p.pos.x, p.pos.y));
        }
    }
    out
}

#[test]
fn osd_probe_fixture_matches_bit_for_bit() {
    let Ok(data) = std::fs::read(model_path()) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(fixture_path()) else {
        return;
    };
    let mgr = TessdataManager::load_mem_buffer("osd.traineddata", &data).unwrap();
    let clf = load_static_classifier(&mgr, ClassifyParams::osd()).expect("osd static classifier");
    let cases = parse_cases(&text);
    assert!(!cases.is_empty(), "fixture has no cases");

    for case in &cases {
        let outline = outline_from(case);
        let cblob = CBlob::new(vec![outline]);
        let mut blob = TBlob::polygonal_copy(&cblob);
        assert_eq!(
            polygons(&blob),
            case.poly,
            "{} orient {} polygon",
            case.name,
            case.orientation
        );

        // osdetect.cpp:323-346 rotation sequence.
        let mut rotation = FCoord::new(1.0, 0.0);
        for _ in 0..case.orientation {
            rotation.rotate(FCoord::new(0.0, 1.0));
        }
        blob.normalize(
            Some(rotation),
            case.norm[0],
            case.norm[1],
            case.norm[2],
            case.norm[3],
            case.norm[4],
            case.norm[5],
        );
        let nbox = blob.bounding_box();
        assert_eq!(
            [nbox.left, nbox.bottom, nbox.right, nbox.top],
            case.nbox,
            "{} orient {} normalised box",
            case.name,
            case.orientation
        );
        assert_eq!(
            polygons(&blob),
            case.npoly,
            "{} orient {} normalised polygon",
            case.name,
            case.orientation
        );

        let (fx, _bl, cn) = intfx::extract_features(&blob, false);
        let got_fx = [
            fx.length,
            fx.xmean as i32,
            fx.ymean as i32,
            fx.rx as i32,
            fx.ry as i32,
            fx.num_bl as i32,
            fx.num_cn as i32,
            fx.width as i32,
            fx.ybottom as i32,
            fx.ytop as i32,
        ];
        assert_eq!(
            got_fx, case.fx,
            "{} orient {} fx",
            case.name, case.orientation
        );
        let got_features: Vec<(i32, i32, i32)> = cn
            .iter()
            .map(|f| (f.x as i32, f.y as i32, f.theta as i32))
            .collect();
        assert_eq!(
            got_features, case.features,
            "{} orient {} features",
            case.name, case.orientation
        );

        let choices = clf.classify_blob(&blob);
        let got_choices: Vec<(i32, u32, u32, i32)> = choices
            .iter()
            .map(|c| {
                (
                    c.unichar_id,
                    c.rating.to_bits(),
                    c.certainty.to_bits(),
                    c.script_id,
                )
            })
            .collect();
        assert_eq!(
            got_choices, case.choices,
            "{} orient {} choices",
            case.name, case.orientation
        );
    }
}
