use super::*;

fn m(kind: Kind) -> &'static Model {
    model(kind).as_ref().expect("model loads")
}

fn call(v: Value) -> Value {
    run(&serde_json::to_vec(&v).unwrap())
}

/// Every name in test/reference.json (written by test/reference.py from Python probablepeople
/// 0.5.6): same tokens; with each of the generic, person and company models the same label for
/// every token, the same tagged parts and name type and the same RepeatedLabelError cases; for
/// the cases that have them, the exact model attributes of every token; and the same Double
/// Metaphone codes for every word in the list.
#[test]
fn probablepeople_parity() {
    let r: Value = serde_json::from_str(include_str!("../test/reference.json")).unwrap();
    let cases = r["cases"].as_array().unwrap();
    let (mut tokens, mut attr_checks, mut errors, mut tagged) = (0, 0, 0, 0);
    let mut bad = vec![];
    for c in cases {
        let input = c["input"].as_str().unwrap();
        let toks = tokenize(input);
        let want_toks: Vec<String> = c["tokens"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
        if toks != want_toks {
            bad.push(format!("tokens {input:?}: {toks:?} vs {want_toks:?}"));
            continue;
        }
        if let Some(attrs) = c.get("attrs").and_then(|a| a.as_array()) {
            let got = token_attrs(&toks);
            for (t, want) in attrs.iter().enumerate() {
                let want: Vec<(String, f64)> = want.as_array().unwrap().iter().map(|p| (p[0].as_str().unwrap().to_owned(), p[1].as_f64().unwrap())).collect();
                if got[t] != want {
                    bad.push(format!("attrs {input:?} token {t}: {:?} vs {want:?}", got[t]));
                }
                attr_checks += 1;
            }
        }
        for (name, kind) in [("generic", Kind::Generic), ("person", Kind::Person), ("company", Kind::Company)] {
            let want = &c[name];
            let parsed = parse(m(kind), input);
            let labels: Vec<&str> = parsed.iter().map(|(_, l)| l.as_str()).collect();
            let want_labels: Vec<&str> = want["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
            tokens += labels.len();
            if labels != want_labels {
                bad.push(format!("{name} labels {input:?}: {labels:?} vs {want_labels:?}"));
                continue;
            }
            match (tag(&parsed), want["tag"].get("error")) {
                (Err(label), Some(_)) => {
                    errors += 1;
                    if label != want["tag"]["label"].as_str().unwrap() {
                        bad.push(format!("{name} repeated label {input:?}: {label} vs {}", want["tag"]["label"]));
                    }
                }
                (Ok((parts, kind)), None) => {
                    tagged += 1;
                    let w = want["tag"]["parts"].as_object().unwrap();
                    let got: Vec<(&str, &str)> = parts.iter().map(|(l, v)| (l.as_str(), v.as_str())).collect();
                    let want_parts: Vec<(&str, &str)> = w.iter().map(|(l, v)| (l.as_str(), v.as_str().unwrap())).collect();
                    if got != want_parts || kind != want["tag"]["type"].as_str().unwrap() {
                        bad.push(format!("{name} tag {input:?}: {got:?} {kind} vs {want_parts:?} {}", want["tag"]["type"]));
                    }
                }
                (g, w) => bad.push(format!("{name} tag {input:?}: {g:?} vs error {w:?}")),
            }
        }
    }
    let words = r["metaphone"].as_array().unwrap();
    for w in words {
        let (p, s) = double_metaphone(w[0].as_str().unwrap());
        if p != w[1].as_str().unwrap() || s != w[2].as_str().unwrap() {
            bad.push(format!("metaphone {:?}: ({p}, {s}) vs ({}, {})", w[0], w[1], w[2]));
        }
    }
    assert!(bad.is_empty(), "{} differences, first: {:#?}", bad.len(), &bad[..bad.len().min(8)]);
    assert_eq!(cases.len(), 6636);
    assert!(tokens > 58_000 && attr_checks > 700 && errors > 700 && tagged > 19_000 && words.len() > 9_000, "{tokens} {attr_checks} {errors} {tagged}");
}

#[test]
fn person_with_title_suffix_and_nickname() {
    let r = call(json!({ "id": 7, "name": "Dr. Robert \"Bob\" A. Smith Jr." }));
    assert_eq!(r["id"], 7);
    let p = &r["parsed_name"];
    assert_eq!(p["parsed"], true);
    assert_eq!(p["type"], "Person");
    assert_eq!(
        p["parts"],
        json!({ "PrefixOther": "Dr.", "GivenName": "Robert", "Nickname": "\"Bob\"", "MiddleInitial": "A.", "Surname": "Smith", "SuffixGenerational": "Jr." })
    );
    // Keys come back in name order, as probablepeople returns them.
    let keys: Vec<&String> = p["parts"].as_object().unwrap().keys().collect();
    assert_eq!(keys[0], "PrefixOther");
}

#[test]
fn last_name_first() {
    let r = call(json!({ "name": "Smith, John A." }));
    assert_eq!(r["parsed_name"]["parts"], json!({ "Surname": "Smith", "GivenName": "John", "MiddleInitial": "A." }));
}

#[test]
fn household_and_corporation() {
    let r = call(json!({ "name": "John & Jane Smith" }));
    assert_eq!(r["parsed_name"]["type"], "Household");
    assert_eq!(r["parsed_name"]["parts"], json!({ "GivenName": "John", "And": "&", "SecondGivenName": "Jane", "Surname": "Smith" }));
    let r = call(json!({ "name": "Acme Widgets, Inc." }));
    assert_eq!(r["parsed_name"]["type"], "Corporation");
    assert_eq!(r["parsed_name"]["parts"], json!({ "CorporationName": "Acme Widgets", "CorporationLegalType": "Inc." }));
}

#[test]
fn model_type_option() {
    // The person model reads a company-looking string as a person's name.
    let r = call(json!({ "name": "Next Level LLC", "_options": { "type": "person" } }));
    assert_eq!(r["parsed_name"]["type"], "Person");
    let r = call(json!({ "name": "Next Level LLC", "_options": { "type": "company" } }));
    assert_eq!(r["parsed_name"]["type"], "Corporation");
    assert_eq!(r["parsed_name"]["parts"]["CorporationLegalType"], "LLC");
}

#[test]
fn several_fields_and_tokens() {
    let r = call(json!({
        "buyer": "Ms. Ana Lima", "seller": { "contact": "Smith & Sons LLC" },
        "_options": { "fields": ["buyer", "seller.contact"], "into": "names", "include_tokens": true }
    }));
    assert_eq!(r["names"]["buyer"]["parts"]["Surname"], "Lima");
    assert_eq!(r["names"]["seller.contact"]["type"], "Corporation");
    assert_eq!(r["names"]["buyer"]["tokens"][0], json!({ "token": "Ms.", "label": "PrefixMarital" }));
}

#[test]
fn repeated_label_is_reported_not_guessed() {
    // Python: probablepeople.tag("John Smith John Smith", "person") raises RepeatedLabelError (GivenName).
    let r = call(json!({ "name": "John Smith John Smith", "_options": { "type": "person" } }));
    let p = &r["parsed_name"];
    assert_eq!(p["parsed"], false);
    assert_eq!(p["repeated_label"], "GivenName");
    assert_eq!(p["parts"], Value::Null);
    assert_eq!(p["tokens"].as_array().unwrap().len(), 4);
}

#[test]
fn must_not_parse_empty_or_punctuation_as_a_name() {
    for s in ["", "   ", ",", "()", ";;"] {
        let r = call(json!({ "name": s }));
        assert_eq!(r["parsed_name"]["parsed"], false, "{s:?}");
        assert_eq!(r["parsed_name"]["error"], "no name");
    }
    // A plain person's name is not turned into a company.
    assert_ne!(call(json!({ "name": "Mary Ann Smith" }))["parsed_name"]["type"], "Corporation");
}

#[test]
fn batch_list() {
    let r = call(json!({
        "rows": [ { "id": 1, "name": "Mr. and Mrs. John Smith" }, "Johnson & Johnson", { "id": 3 } ],
        "_options": { "list": "rows" }
    }));
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows[0]["parsed_name"]["type"], "Household");
    assert_eq!(rows[1]["name"], "Johnson & Johnson");
    assert_eq!(rows[1]["parsed_name"]["type"], "Corporation");
    assert_eq!(rows[2]["parsed_name"]["error"], "no name");
    assert_eq!(r["name_parser_summary"], json!({ "parsed": 2, "repeated_label": 0, "no_name": 1 }));
}

#[test]
fn errors() {
    assert_eq!(call(json!({ "full_name": "John Smith" }))["ok"], false);
    assert_eq!(call(json!({ "name": "John Smith", "_options": { "limit": 3 } }))["ok"], false);
    assert_eq!(call(json!({ "name": "John Smith", "_options": { "type": "household" } }))["ok"], false);
    assert_eq!(call(json!({ "name": "John Smith", "_options": { "field": "name", "fields": ["name"] } }))["ok"], false);
    assert_eq!(call(json!({ "name": "x", "_options": { "list": "name" } }))["ok"], false);
    assert_eq!(call(json!("text"))["ok"], false);
    assert_eq!(run(b"{bad")["ok"], false);
}

#[test]
fn double_metaphone_examples() {
    assert_eq!(double_metaphone("smith"), ("SM0".into(), "XMT".into()));
    assert_eq!(double_metaphone("schmidt"), ("XMT".into(), "SMT".into()));
    assert_eq!(double_metaphone("michael"), ("MKL".into(), "MXL".into()));
    assert_eq!(double_metaphone(""), ("".into(), "".into()));
}

#[test]
fn name_tables() {
    let n = names();
    assert_eq!(n.ratios.restarts.len(), 154_292usize.div_ceil(32));
    assert!(ratio("JOHN").unwrap() > 0.9);
    assert_eq!(ratio("AA"), Some(0.0));
    assert_eq!(ratio("NOTANAMEATALLXYZ"), None);
    assert_eq!(gender("abbey"), Some(1.0));
    assert_eq!(gender("aaron"), Some(0.008264462809917357));
    assert_eq!(gender("ABBEY"), None);
}

#[test]
fn model_shapes() {
    for kind in [Kind::Generic, Kind::Person, Kind::Company] {
        let md = m(kind);
        assert!(md.labels.len() > 10 && md.attr_features.len() > 1000, "{kind:?}");
    }
}
