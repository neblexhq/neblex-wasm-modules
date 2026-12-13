//! M5: the LSTM dictionary's user word and user pattern tries.
//!
//! The fixture is a deliberately degraded rendering of "blorptastic" that
//! the LSTM reads as "blots" on its own. Adding the word (or a pattern that
//! accepts it) makes the beam choose the full word, and the oracle's PSM 8
//! output changes with it: the word confidence goes from 0 to 32.265808.
//! These tests drive the same `Dict::LoadLSTM` path the CLI uses.

use std::path::PathBuf;

use tesseract_core::api::{PageSegMode, Tesseract, UserDictOptions};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load() -> Option<(Tesseract, tesseract_core::api::RawPix)> {
    let trained = root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return None;
    }
    let bytes = std::fs::read(&trained).unwrap();
    let image = std::fs::read(root().join("tests/images/blorptastic.png")).unwrap();
    let raw = Tesseract::decode_image(&image).unwrap();
    Some((Tesseract::from_traineddata(&bytes).unwrap(), raw))
}

/// `PSM_SINGLE_WORD` takes `recognize_page_as_line`, the same whole-image
/// crop the oracle uses for the plain single-word read.
fn read(ocr: &mut Tesseract, raw: &tesseract_core::api::RawPix) -> String {
    let lines = ocr.recognize_page(raw, PageSegMode::SingleWord).unwrap();
    assert_eq!(lines.len(), 1, "one line");
    lines[0].text.clone()
}

#[test]
fn user_words_fix_the_reading() {
    let Some((mut ocr, raw)) = load() else { return };

    assert_eq!(read(&mut ocr, &raw), "blots");

    let words = root().join("tests/fixtures/userdict-words.txt");
    let options = UserDictOptions {
        user_words_file: words.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let bytes = std::fs::read(root().join(".oracle/tessdata/eng.traineddata")).unwrap();
    let mut ocr = Tesseract::from_traineddata_with_user_dict(&bytes, &options).unwrap();

    assert_eq!(read(&mut ocr, &raw), "blorptastic");
}

#[test]
fn user_patterns_fix_the_reading() {
    let Some((_ocr, raw)) = load() else { return };

    let patterns = root().join("tests/fixtures/userdict-pattern.txt");
    let options = UserDictOptions {
        user_patterns_file: patterns.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let bytes = std::fs::read(root().join(".oracle/tessdata/eng.traineddata")).unwrap();
    let mut ocr = Tesseract::from_traineddata_with_user_dict(&bytes, &options).unwrap();

    assert_eq!(read(&mut ocr, &raw), "blorptastic");
}

fn temp_dict_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tesseract-rust-m5-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The suffix form resolves against `<datapath>/<lang>.` exactly as
/// `language_data_path_prefix` does in `Dict::LoadLSTM`.
#[test]
fn user_words_suffix_resolves_against_the_language_prefix() {
    let Some((_ocr, raw)) = load() else { return };
    let dir = temp_dict_dir("words-suffix");
    std::fs::write(dir.join("eng.userwords"), "blorptastic\n").unwrap();
    let options = UserDictOptions {
        user_words_suffix: "userwords".into(),
        language_data_path_prefix: dir.join("eng.").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let bytes = std::fs::read(root().join(".oracle/tessdata/eng.traineddata")).unwrap();
    let mut ocr = Tesseract::from_traineddata_with_user_dict(&bytes, &options).unwrap();
    assert_eq!(read(&mut ocr, &raw), "blorptastic");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn user_patterns_suffix_resolves_against_the_language_prefix() {
    let Some((_ocr, raw)) = load() else { return };
    let dir = temp_dict_dir("patterns-suffix");
    std::fs::write(dir.join("eng.userpatterns"), "blorptasti\\c\n").unwrap();
    let options = UserDictOptions {
        user_patterns_suffix: "userpatterns".into(),
        language_data_path_prefix: dir.join("eng.").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let bytes = std::fs::read(root().join(".oracle/tessdata/eng.traineddata")).unwrap();
    let mut ocr = Tesseract::from_traineddata_with_user_dict(&bytes, &options).unwrap();
    assert_eq!(read(&mut ocr, &raw), "blorptastic");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `user_words_file` wins over `user_words_suffix`, as `Dict::LoadLSTM` does.
#[test]
fn user_words_file_wins_over_the_suffix() {
    let Some((_ocr, raw)) = load() else { return };
    let dir = temp_dict_dir("words-precedence");
    std::fs::write(dir.join("eng.userwords"), "nothing\n").unwrap();
    let options = UserDictOptions {
        user_words_file: root()
            .join("tests/fixtures/userdict-words.txt")
            .to_string_lossy()
            .into_owned(),
        user_words_suffix: "userwords".into(),
        language_data_path_prefix: dir.join("eng.").to_string_lossy().into_owned(),
        ..Default::default()
    };
    let bytes = std::fs::read(root().join(".oracle/tessdata/eng.traineddata")).unwrap();
    let mut ocr = Tesseract::from_traineddata_with_user_dict(&bytes, &options).unwrap();
    assert_eq!(read(&mut ocr, &raw), "blorptastic");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A missing user file is a diagnostic, not a load failure: the dictionary
/// keeps its three traineddata dawgs and recognition is unchanged.
#[test]
fn a_missing_user_file_falls_back_to_the_traineddata_dictionary() {
    let Some((_ocr, raw)) = load() else { return };

    let options = UserDictOptions {
        user_words_file: root()
            .join("tests/fixtures/does-not-exist.txt")
            .to_string_lossy()
            .into_owned(),
        ..Default::default()
    };
    let bytes = std::fs::read(root().join(".oracle/tessdata/eng.traineddata")).unwrap();
    let mut ocr = Tesseract::from_traineddata_with_user_dict(&bytes, &options).unwrap();
    assert_eq!(read(&mut ocr, &raw), "blots");
}
