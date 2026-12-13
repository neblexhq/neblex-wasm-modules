//! M1 acceptance for the recoder + DAWG runtime: parse the *real* eng
//! components from the oracle's eng.traineddata. The structural facts
//! (entry/edge counts, exact byte spans) were verified against a Python
//! byte-walk during M1-4.

use std::path::Path;

use tesseract_core::ccutil::tessdatamanager::{TessdataManager, TessdataType};
use tesseract_core::ccutil::unicharcompress::UnicharCompress;
use tesseract_core::dict::SquishedDawg;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn eng_manager() -> Option<TessdataManager> {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return None;
    }
    let bytes = std::fs::read(&trained).unwrap();
    Some(TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap())
}

#[test]
fn parses_real_eng_recoder() {
    let Some(mgr) = eng_manager() else { return };
    let mut fp = mgr
        .get_component(TessdataType::LstmRecoder)
        .expect("recoder component");
    fp.set_swap(mgr.swap());
    let byte_len = mgr
        .component_bytes(TessdataType::LstmRecoder)
        .unwrap()
        .len();

    let recoder = UnicharCompress::deserialize(&mut fp).expect("parse eng recoder");
    assert_eq!(
        fp.offset(),
        byte_len,
        "recoder must consume the component exactly"
    );
    // Python byte-walk: 112 entries, null_char=110, codes are single ints.
    assert_eq!(recoder.size(), 112);
    assert_eq!(recoder.code_range(), 111);
    // C++ LoadRecoder guard: space (id 0) must map to code [0].
    assert!(recoder.verify_space_passthrough());
    // eng recodes most ids to their own number, but Joined (id 1) and
    // Broken (id 2) share the null code [110]. C++ decoder_ insertion is
    // "last wins" (unordered_map operator=), so decode([110]) yields 2 —
    // faithfully reproduced here.
    let mut code = Default::default();
    assert_eq!(recoder.encode_unichar(1, &mut code), 1);
    assert_eq!(code.at(0), 110);
    assert_eq!(recoder.decode_unichar(&code), 2);
    recoder.encode_unichar(5, &mut code);
    assert_eq!(recoder.decode_unichar(&code), 5);
}

#[test]
fn parses_real_eng_dawgs() {
    let Some(mgr) = eng_manager() else { return };
    for (ty, expect_edges) in [
        (TessdataType::LstmPuncDawg, 539u32),
        (TessdataType::LstmSystemDawg, 461848),
        (TessdataType::LstmNumberDawg, 591),
    ] {
        let mut fp = mgr
            .get_component(ty)
            .unwrap_or_else(|| panic!("{ty:?} component"));
        fp.set_swap(mgr.swap());
        let dawg = SquishedDawg::read(&mut fp).unwrap_or_else(|e| panic!("{ty:?}: {e}"));
        assert_eq!(dawg.num_edges(), expect_edges, "{ty:?}");
        assert_eq!(dawg.unicharset_size(), 112);
        // every loaded dawg has at least one forward edge from the root
        assert!(dawg.num_forward_edges_in_node0 > 0);
    }
}
