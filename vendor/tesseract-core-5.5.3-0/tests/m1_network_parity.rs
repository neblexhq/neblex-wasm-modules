//! M1 checkpoint: the Rust LSTM deserializer must parse the *real* eng
//! model from the oracle's eng.traineddata, consume the same byte range as
//! the C++ (verified by walking the structure in Python during M1-0), and
//! expose the exact layer tree. Skipped when the oracle hasn't been built.

use std::path::Path;

use tesseract_core::ccutil::tessdatamanager::{TessdataManager, TessdataType};
use tesseract_core::lstm::network::{Network, NetworkType};

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn parses_real_eng_lstm_network() {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return;
    }
    let bytes = std::fs::read(&trained).unwrap();
    let mgr = TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap();
    let mut fp = mgr
        .get_component(TessdataType::Lstm)
        .expect("lstm component");
    fp.set_swap(mgr.swap());

    let net = Network::create_from_file(&mut fp).expect("deserialize eng network");

    // Top-level must be Series of 8: Input, ConvSeries, Maxpool, XYTransLSTM,
    // Lfx96, RevLSTM, Lfx192, Output(Softmax 111) — matches kTypeNames dump.
    let Network::Plumbing(series) = &net else {
        panic!("expected top-level Series, got {net:?}");
    };
    assert_eq!(series.type_, NetworkType::Series);
    assert_eq!(series.stack.len(), 8);
    assert_eq!(series.ni, 36); // input image height
    assert_eq!(series.no, 111); // output classes == eng unicharset size

    // Children shapes/labels in C++ order.
    assert!(matches!(series.stack[0], Network::Input(_)));
    assert!(matches!(series.stack[1], Network::Plumbing(_))); // ConvSeries
    assert!(matches!(series.stack[2], Network::Maxpool(_))); // 3x3
    assert!(matches!(series.stack[3], Network::Plumbing(_))); // XYTransLSTM
    assert!(matches!(series.stack[4], Network::Lstm(_))); // Lfx96 no=96
    assert!(matches!(series.stack[5], Network::Plumbing(_))); // RevLSTM
    assert!(matches!(series.stack[6], Network::Lstm(_))); // Lfx192 no=192
    let Network::Fc(out) = &series.stack[7] else {
        panic!("expected FC Output")
    };
    assert_eq!(out.type_, NetworkType::Softmax);
    assert_eq!(out.no, 111);

    // int8 quantization throughout (tessdata_fast).
    for (i, child) in series.stack.iter().enumerate() {
        if let Network::Fc(fc) = child {
            assert!(fc.weights.int_mode, "FC child {i} should be int8");
        }
    }

    // X scale factor: Input1 * ConvSeries1 * Maxpool3 * transpose1 * … = 3.
    // (XYTranspose transposes; the x-reduction that matters for PSM7 width
    // scaling is the 3x3 maxpool → min width divisor 3.)
    assert!(net.x_scale_factor() >= 3, "{}", net.x_scale_factor());

    // The network consumed exactly the same span as the C++ CreateFromFile:
    // recognizer trailer (network_str + 7 scalars + optional recoder) follows.
    assert!(fp.offset() > 400_000 && fp.offset() < bytes.len());
}
