use super::*;

fn cfg_from(opts: &Value) -> Config {
    options(&json!(opts)).unwrap_or_else(|e| panic!("reference options {opts}: {e}")).config
}

/// What dateutil returned, in the reference's shape.
fn as_reference(r: &Result<DateResult, PyErr>) -> Value {
    match r {
        Ok(r) => {
            let mut o = json!({ "iso": isoformat(r), "tz": r.tzname, "offset": r.offset });
            if let Some(s) = &r.skipped {
                o["skipped"] = json!(s);
            }
            if let Some(w) = &r.warning {
                o["warning"] = json!(w);
            }
            o
        }
        Err(e) => json!({ "error": [e.kind, e.message] }),
    }
}

#[test]
fn dateutil_parity() {
    let r: Value = serde_json::from_str(include_str!("../test/reference.json")).unwrap();
    let cases = r["cases"].as_array().unwrap();
    let mut bad = vec![];
    for c in cases {
        let text = c["text"].as_str().unwrap();
        let got = as_reference(&parse_date(text, &cfg_from(&c["options"])));
        let mut want = c.clone();
        let w = want.as_object_mut().unwrap();
        for k in ["text", "options", "label"] {
            w.remove(k);
        }
        if got != want {
            bad.push(format!("{} {:?} {}: got {got}, dateutil {want}", c["label"], text, c["options"]));
        }
    }
    assert!(cases.len() > 30000, "{} cases", cases.len());
    assert!(bad.is_empty(), "{} of {} differ:\n{}", bad.len(), cases.len(), bad.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

fn one(text: &str, opts: Value) -> Value {
    let mut rec = json!({ "date": text });
    rec["_options"] = opts;
    run(serde_json::to_vec(&rec).unwrap().as_slice())["dates"]["date"].clone()
}

#[test]
fn record_parses_date_field() {
    let out = run(br#"{"id": 7, "date": "March 5th, 2024 5pm"}"#);
    assert_eq!(out["id"], 7);
    let d = &out["dates"]["date"];
    assert_eq!(d["parsed"], true);
    assert_eq!(d["iso"], "2024-03-05T17:00:00");
    assert_eq!(d["date"], "2024-03-05");
    assert_eq!(d["time"], "17:00:00");
    assert_eq!(d["offset"], Value::Null);
    assert_eq!(d["ambiguous"], false);
    assert_eq!(d["filled"], json!([]));
}

#[test]
fn offsets_and_zone_names() {
    let d = one("Thu, 25 Sep 2003 10:49:41 -0300", json!({}));
    assert_eq!(d["iso"], "2003-09-25T10:49:41-03:00");
    assert_eq!(d["offset_seconds"], -10800);
    assert_eq!(d["tz"], Value::Null);
    let d = one("2024-03-05T17:30:00Z", json!({}));
    assert_eq!(d["iso"], "2024-03-05T17:30:00+00:00");
    assert_eq!(d["tz"], "UTC");
    // dateutil reads GMT+3 as "my time +3 is GMT".
    assert_eq!(one("10:00 GMT+3", json!({"default": "2024-01-01"}))["iso"], "2024-01-01T10:00:00-03:00");
    // Unknown names give a naive result and dateutil's warning.
    let d = one("2024-03-05 10:00 EST", json!({}));
    assert_eq!(d["iso"], "2024-03-05T10:00:00");
    assert!(d["warning"].as_str().unwrap().starts_with("tzname EST identified but not understood"));
    let d = one("2024-03-05 10:00 EST", json!({"tzinfos": {"EST": -18000}}));
    assert_eq!(d["iso"], "2024-03-05T10:00:00-05:00");
    assert_eq!(d["tz"], "EST");
    assert_eq!(one("2024-03-05 10:00 -0500", json!({"ignoretz": true}))["iso"], "2024-03-05T10:00:00");
}

#[test]
fn day_month_order_and_ambiguity() {
    let d = one("03/05/2024", json!({}));
    assert_eq!(d["date"], "2024-03-05");
    assert_eq!(d["ambiguous"], true);
    let d = one("03/05/2024", json!({"dayfirst": true}));
    assert_eq!(d["date"], "2024-05-03");
    assert_eq!(d["ambiguous"], true);
    assert_eq!(one("13/05/2024", json!({}))["ambiguous"], false);
    assert_eq!(one("13/05/2024", json!({}))["date"], "2024-05-13");
    assert_eq!(one("2024-03-05", json!({}))["ambiguous"], false);
    assert_eq!(one("5 Mar 2024", json!({}))["ambiguous"], false);
    // yearfirst would read it as 2005-03-24.
    assert_eq!(one("5 Mar 24", json!({}))["ambiguous"], true);
    assert_eq!(one("10-09-03", json!({"yearfirst": true}))["date"], "2010-09-03");
}

#[test]
fn defaults_and_two_digit_years() {
    // Without a default: 2000-01-01, two-digit years 1950-2049.
    let d = one("5pm", json!({}));
    assert_eq!(d["iso"], "2000-01-01T17:00:00");
    assert_eq!(d["filled"], json!(["year", "month", "day"]));
    assert_eq!(one("1/2/49", json!({}))["date"], "2049-01-02");
    assert_eq!(one("1/2/50", json!({}))["date"], "1950-01-02");
    // A default stands in for today: two-digit years within 50 years of its year.
    assert_eq!(one("1/2/70", json!({"default": "2026-12-10"}))["date"], "2070-01-02");
    assert_eq!(one("1/2/77", json!({"default": "2026-12-10"}))["date"], "1977-01-02");
    // Missing day past the end of the month falls back to the month's last day.
    assert_eq!(one("Feb 2023", json!({"default": "2010-01-31T09:30:00"}))["iso"], "2023-02-28T09:30:00");
    assert_eq!(one("March 5", json!({"default": "2026-12-10"}))["filled"], json!(["year", "time"]));
}

#[test]
fn fuzzy_and_tokens() {
    let d = one("Invoice dated 3rd of March 2024", json!({"fuzzy_with_tokens": true}));
    assert_eq!(d["date"], "2024-03-03");
    assert_eq!(d["skipped"], json!(["Invoice dated ", " of ", " "]));
    let d = one("Invoice dated 3rd of March 2024", json!({}));
    assert_eq!(d["parsed"], false);
    assert_eq!(d["error"], "Unknown string format: Invoice dated 3rd of March 2024");
    assert_eq!(d["error_type"], "ParserError");
}

#[test]
fn must_not_parse() {
    for (s, err) in [
        ("", "String does not contain a date: "),
        ("hello", "Unknown string format: hello"),
        ("2024-02-30", "day is out of range for month: 2024-02-30"),
        ("25:00", "hour must be in 0..23: 25:00"),
        ("0000-01-01", "year 0 is out of range: 0000-01-01"),
        ("nan", "Unknown string format: nan"),
        ("32/13/2024", "month must be in 1..12: 32/13/2024"),
    ] {
        let d = one(s, json!({}));
        assert_eq!(d["parsed"], false, "{s}");
        assert_eq!(d["error"], err, "{s}");
    }
    assert_eq!(one("Jan 1 99999999999", json!({}))["error_type"], "OverflowError");
    // dateutil quirk kept: "13pm" is 13:00 (the hour isn't checked against a 12-hour clock there).
    assert_eq!(one("13pm", json!({}))["time"], "13:00:00");
    let d = run(br#"{"date": 20240305}"#)["dates"]["date"].clone();
    assert_eq!(d["error"], "Parser must be a string or character stream, not int");
}

#[test]
fn list_fields_and_options() {
    let out = run(br#"{"rows": ["2024-03-05", "garbage", {"due": "03/05/24"}], "_options": {"list": "rows", "fields": "due"}}"#);
    assert_eq!(out["rows"][0]["text"], "2024-03-05");
    assert_eq!(out["rows"][0]["iso"], "2024-03-05T00:00:00");
    assert_eq!(out["rows"][1]["parsed"], false);
    assert_eq!(out["rows"][2]["dates"]["due"]["date"], "2024-03-05");
    assert_eq!(out["date_parser_summary"], json!({"parsed": 2, "failed": 1, "ambiguous": 1}));
    let out = run(br#"{"a": "Jan 5 2024", "b": {"c": ["5pm"]}, "n": 3, "_options": {"fields": "*", "into": "p"}}"#);
    assert_eq!(out["p"]["a"]["date"], "2024-01-05");
    assert_eq!(out["p"]["b.c.0"]["time"], "17:00:00");
    assert_eq!(run(br#"{"x": 1}"#)["ok"], false);
    assert_eq!(run(br#"{"date": "1", "_options": {"bogus": 1}}"#)["error"], "unknown option 'bogus'");
    assert_eq!(run(br#"{"date": "1", "_options": {"default": "2024-13-01"}}"#)["ok"], false);
    assert_eq!(run(br#"{"date": "1", "_options": {"tzinfos": {"X": 90000}}}"#)["ok"], false);
}

#[test]
fn tokenizer_matches_timelex() {
    assert_eq!(timelex("Sep.20.2009"), ["Sep", ".", "20", ".", "2009"]);
    assert_eq!(timelex("4:30:21.447"), ["4", ":", "30", ":", "21.447"]);
    assert_eq!(timelex("10:00a.m."), ["10", ":", "00", "a", ".", "m", "."]);
    assert_eq!(timelex("41,502"), ["41.502"]);
}
