//! M0 acceptance: the Rust `.traineddata` container parser must extract the
//! exact same bytes the C++ oracle works with, for a real (oracle-built)
//! language pack. Runs only when `.oracle/tessdata/eng.traineddata` exists —
//! CI without the oracle silently skips it; the committed
//! `tests/fixtures/eng.lstm-unicharset` still exercises the text parser.

use std::path::Path;

use tesseract_core::ccutil::tessdatamanager::{TessdataManager, TessdataType};

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn parses_real_eng_traineddata() {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh to fetch eng.traineddata");
        return;
    }
    let bytes = std::fs::read(&trained).unwrap();
    let mgr =
        TessdataManager::load_mem_buffer("eng.traineddata", &bytes).expect("parse eng.traineddata");

    // tessdata_fast eng carries an LSTM model + LSTM components.
    assert!(mgr.is_loaded());
    assert!(mgr.is_component_available(TessdataType::Lstm));
    assert!(mgr.is_component_available(TessdataType::LstmUnicharset));
    // version string comes straight from the version component
    assert!(
        mgr.version_string().starts_with("4.") || mgr.version_string().starts_with("5."),
        "unexpected version {}",
        mgr.version_string()
    );

    // The extracted unicharset must byte-match the committed fixture, and the
    // Rust text parser must accept it.
    let unicharset = mgr.component_bytes(TessdataType::LstmUnicharset).unwrap();
    let fixture = std::fs::read(repo_root().join("tests/fixtures/eng.lstm-unicharset")).unwrap();
    assert_eq!(
        unicharset, fixture,
        "lstm-unicharset must match the fixture"
    );

    let mut us = tesseract_core::ccutil::unicharset::Unicharset::new();
    us.load(false, unicharset)
        .expect("load extracted unicharset");
    assert_eq!(us.size(), 112);
}
