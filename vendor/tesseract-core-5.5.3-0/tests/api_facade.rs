//! Gate test for the public facade: `Tesseract::recognize_single_line_bytes`
//! must reproduce the oracle's PSM-7 text for phototest from raw file
//! bytes alone — the same guarantee the M1/M2 internals provide, now
//! through the API surface crates.io users will call.

use std::path::Path;

use tesseract_core::api::Tesseract;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn facade_matches_oracle_psm7_text() {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    let image = repo_root().join("tests/images/phototest.png");
    if !trained.exists() || !image.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return;
    }
    let bytes = std::fs::read(&trained).unwrap();
    let mut ocr = Tesseract::from_traineddata(&bytes).expect("from_traineddata");

    let img_bytes = std::fs::read(&image).unwrap();
    let line = ocr
        .recognize_single_line_bytes(&img_bytes)
        .expect("recognize");
    eprintln!("facade text: {:?}", line.text);
    assert!(!line.words.is_empty(), "expected at least one word");
    assert!(line.words.iter().all(|w| !w.text.is_empty()));
    assert!(
        line.words.iter().all(|w| w.certainty <= 0.0 + 1e-6),
        "certainties are log-probs ≤ 0: {:?}",
        line.words.iter().map(|w| w.certainty).collect::<Vec<_>>()
    );

    let golden =
        std::fs::read_to_string(repo_root().join("tests/golden/phototest-psm7.txt")).unwrap();
    let golden = golden.trim_end();
    assert_eq!(line.text, golden, "facade text must match the oracle");
}

/// The three ways a caller hands the crate bytes it did not produce: a
/// malformed or truncated `.traineddata`, a wrong-format image, an empty
/// buffer. Every one of them has to answer with `Err`, not abort the process —
/// panicking on a corrupt file is the failure mode a library cannot inflict on
/// its consumer.
#[test]
fn the_public_entry_points_reject_malformed_input() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("an empty buffer", Vec::new()),
        ("ascii junk", b"not a traineddata at all".to_vec()),
        ("four zero bytes", vec![0u8; 4]),
        ("a zeroed header", vec![0u8; 4096]),
        ("all ones", vec![0xffu8; 4096]),
        ("a truncated header", (0..192u32).map(|i| i as u8).collect()),
    ];

    for (what, bytes) in &cases {
        let err = Tesseract::from_traineddata(bytes)
            .err()
            .unwrap_or_else(|| panic!("from_traineddata accepted {what}"));
        assert!(
            !err.is_empty(),
            "from_traineddata({what}) must explain the failure"
        );
        assert!(
            Tesseract::decode_image(bytes).is_err(),
            "decode_image accepted {what}"
        );
        assert!(
            !Tesseract::traineddata_has_lstm(bytes),
            "traineddata_has_lstm claimed an LSTM for {what}"
        );
    }
}

/// `traineddata_has_lstm` is what tells a language that cannot be loaded from
/// one that can: it must be true for the LSTM component of a real model, and
/// the container error must name the layer that failed so the CLI can report it.
#[test]
fn the_container_report_names_the_failing_layer() {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return;
    }

    // The real model carries the LSTM component the engine needs.
    let bytes = std::fs::read(&trained).unwrap();
    assert!(
        Tesseract::traineddata_has_lstm(&bytes),
        "eng.traineddata has an LSTM component"
    );

    // A buffer that is not a container at all fails in the container layer; a
    // real container whose components carry no LSTM network fails in the LSTM
    // layer. Each layer names itself so the CLI can report which one.
    // `Tesseract` is not `Debug`, so discard the success value before unwrapping.
    let err = Tesseract::from_traineddata(b"junk")
        .map(|_| ())
        .unwrap_err();
    assert!(
        err.starts_with("traineddata:"),
        "the container layer names itself: {err}"
    );

    let osd = repo_root().join(".oracle/tessdata/osd.traineddata");
    if !osd.exists() {
        eprintln!("skip the LSTM-layer half: no osd.traineddata");
        return;
    }
    let osd = std::fs::read(&osd).unwrap();
    assert!(
        !Tesseract::traineddata_has_lstm(&osd),
        "osd carries no LSTM component, which is why the port skips it"
    );
    let err = Tesseract::from_traineddata(&osd).map(|_| ()).unwrap_err();
    assert!(
        err.starts_with("lstm load:"),
        "the LSTM layer names itself: {err}"
    );
}
