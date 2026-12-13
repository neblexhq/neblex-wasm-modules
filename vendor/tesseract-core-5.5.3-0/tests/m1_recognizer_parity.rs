//! M1 acceptance for the recognizer wiring: `LstmRecognizer::load` must
//! parse the whole eng LSTM stack from the oracle's eng.traineddata —
//! network, trailer fields, recoder, and the three LSTM dawgs — with the
//! facts verified against C++ during M1 exploration (network_str,
//! null_char=110, 112-entry recoder, flags 0x41).

use std::path::Path;

use tesseract_core::ccutil::tessdatamanager::TessdataManager;
use tesseract_core::lstm::recognizer::{LstmRecognizer, TF_COMPRESS_UNICHARSET, TF_INT_MODE};

fn eng_manager() -> Option<TessdataManager> {
    let trained =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return None;
    }
    let bytes = std::fs::read(&trained).unwrap();
    Some(TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap())
}

#[test]
fn loads_real_eng_recognizer() {
    let Some(mgr) = eng_manager() else { return };
    let rec = LstmRecognizer::load(&mgr).expect("load eng recognizer");

    assert_eq!(
        rec.network_str,
        "[1,36,0,1Ct3,3,16Mp3,3Lfys48Lfx96Lrx96Lfx192O1c1]"
    );
    assert_eq!(rec.null_char, 110);
    assert_eq!(rec.training_flags, TF_INT_MODE | TF_COMPRESS_UNICHARSET);
    // Trailer values as shipped in eng fast (byte-probed from the container).
    assert_eq!(rec.training_iteration, 6352400);
    assert_eq!(rec.sample_iteration, 6352704);
    assert_eq!(rec.adam_beta, 0.999);
    assert_eq!(rec.learning_rate, 0.001);
    assert_eq!(rec.momentum, 0.5);
    assert_eq!(rec.unicharset.size(), 112);
    assert_eq!(rec.recoder().size(), 112);
    assert_eq!(rec.recoder().code_range(), 111);
    assert!(rec.is_recoding());
    // O1c1 = LstmSoftmax + NT_SOFTMAX → LT_CTC → NOT simple text output.
    assert!(!rec.simple_text_output());
    // Dictionary: all three LSTM dawgs must have loaded.
    let dict = rec.dict().expect("eng dawgs load");
    assert_eq!(dict.dawgs.len(), 3);
}
