use super::*;

fn cfg_from(opts: &Value) -> Config {
    let mut o = opts.as_object().cloned().unwrap_or_default();
    if let Some(n) = o.get("normalization").cloned() {
        if n.is_null() {
            o.insert("normalization".into(), Value::Null);
        }
    }
    options(&Value::Object(o)).expect("reference options parse").config
}

#[test]
fn ftfy_parity() {
    let r: Value = serde_json::from_str(include_str!("../test/reference.json")).unwrap();
    let cases = r["cases"].as_array().unwrap();
    let (mut bad, mut steps_checked) = (vec![], 0);
    for c in cases {
        let text = c["text"].as_str().unwrap();
        let cfg = cfg_from(&c["options"]);
        let (fixed, steps) = fix_text(text, &cfg);
        if fixed != c["fixed"].as_str().unwrap() {
            bad.push(format!("{}: {:?} -> {:?}, ftfy {:?}", c["label"], text, fixed, c["fixed"]));
            continue;
        }
        if c.get("explain_fixed").is_none() {
            let want: Vec<(String, String)> =
                c["steps"].as_array().unwrap().iter().map(|s| (s[0].as_str().unwrap().into(), s[1].as_str().unwrap().into())).collect();
            let got: Vec<(String, String)> = steps.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            if got != want {
                bad.push(format!("{}: {:?} steps {:?}, ftfy {:?}", c["label"], text, got, want));
            }
            steps_checked += 1;
        }
        if let Some(e) = c.get("fix_encoding").and_then(|v| v.as_str()) {
            let t: Vec<char> = text.chars().collect();
            let got: String = fix_encoding(&t).into_iter().collect();
            if got != e {
                bad.push(format!("{} fix_encoding: {:?} -> {:?}, ftfy {:?}", c["label"], text, got, e));
            }
        }
    }
    assert!(cases.len() > 6000 && steps_checked > 6000, "{} cases, {} with steps", cases.len(), steps_checked);
    assert!(bad.is_empty(), "{} of {} differ:\n{}", bad.len(), cases.len(), bad.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn record_fixes_field_in_place() {
    let out = run(r#"{"id": 7, "text": "CafÃ© donâ€™t"}"#.as_bytes());
    assert_eq!(out["text"], "Café don't");
    assert_eq!(out["id"], 7);
    assert_eq!(out["text_fixes"]["changed"], 1);
    assert_eq!(out["text_fixes"]["fixes"][0]["from"], "CafÃ© donâ€™t");
    assert_eq!(out["text_fixes"]["fixes"][0]["steps"][0], json!(["encode", "sloppy-windows-1252"]));
}

#[test]
fn every_text_field_and_nested() {
    let out = run(r#"{"a": "Ã¼ber", "b": {"c": ["fine", "ï¬\u0081x"]}, "n": 3, "_options": {"fields": "*", "explain": false}}"#.as_bytes());
    assert_eq!(out["a"], "über");
    assert_eq!(out["b"]["c"][0], "fine");
    assert_eq!(out["text_fixes"]["changed"], 2);
    assert!(out["text_fixes"]["fixes"][0].get("steps").is_none());
    assert_eq!(out["text_fixes"]["fixes"][1]["field"], "b.c.1");
}

#[test]
fn list_of_strings_and_objects() {
    let out = run(r#"{"rows": ["ok", "Ã©tÃ©", {"text": "&lt;b&gt;"}], "_options": {"list": "rows"}}"#.as_bytes());
    assert_eq!(out["rows"][0], json!({"text": "ok", "changed": false}));
    assert_eq!(out["rows"][1]["text"], "été");
    assert_eq!(out["rows"][2]["text"], "<b>");
    assert_eq!(out["text_fixer_summary"], json!({"items_changed": 2, "fields_changed": 2}));
}

#[test]
fn clean_text_must_not_change() {
    for s in ["plain", "Café", "naïve résumé", "Москва", "日本語", "😀", "I'm 5'10\" tall", "x &amp y"] {
        let (fixed, steps) = fix_text(s, &Config::default());
        assert_eq!(fixed, s, "{s}");
        assert!(steps.is_empty(), "{s}: {steps:?}");
    }
}

#[test]
fn options_toggle_fixers() {
    let out = run(r#"{"text": "“ﬁne”", "_options": {"uncurl_quotes": false, "fix_latin_ligatures": false}}"#.as_bytes());
    assert_eq!(out["text"], "“ﬁne”");
    let out = run(r#"{"text": "&eacute;", "_options": {"unescape_html": false}}"#.as_bytes());
    assert_eq!(out["text"], "&eacute;");
}

#[test]
fn errors() {
    assert_eq!(run(b"nope")["ok"], false);
    assert_eq!(run(br#"{"name": "x"}"#)["ok"], false);
    assert_eq!(run(br#"{"text": "x", "_options": {"wat": 1}}"#)["error"], "unknown option 'wat'");
    assert_eq!(run(br#"{"text": "x", "_options": {"list": "rows"}}"#)["ok"], false);
    assert_eq!(run(br#"[1]"#)[0]["ok"], false);
}

#[test]
fn nfc_basics() {
    let s: Vec<char> = "e\u{301}\u{1100}\u{1161}\u{11a8}\u{212b}".chars().collect();
    assert_eq!(nfc(&s).into_iter().collect::<String>(), "é각Å");
}

#[test]
fn ftfy_heuristics_kept() {
    // ftfy reads a lone "Â " as a garbled non-breaking space, even in clean text; the port keeps that.
    assert_eq!(fix_text("Â is a letter", &Config::default()).0, "\u{a0}is a letter");
}
