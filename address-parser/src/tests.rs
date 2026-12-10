use super::*;

fn m() -> &'static Model {
    model().as_ref().expect("model loads")
}

fn call(v: Value) -> Value {
    run(&serde_json::to_vec(&v).unwrap())
}

/// Every address in test/reference.json (written by test/reference.py from Python usaddress
/// 0.5.16): same tokens, same label for every token, same tagged parts and address type, the same
/// RepeatedLabelError cases, and for the first cases the exact model attributes of every token.
#[test]
fn usaddress_parity() {
    let r: Value = serde_json::from_str(include_str!("../test/reference.json")).unwrap();
    let cases = r["cases"].as_array().unwrap();
    let (mut tokens, mut attr_checks, mut errors) = (0, 0, 0);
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
        let parsed = parse(m(), input);
        let labels: Vec<&str> = parsed.iter().map(|(_, l)| l.as_str()).collect();
        let want_labels: Vec<&str> = c["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        tokens += labels.len();
        if labels != want_labels {
            bad.push(format!("labels {input:?}: {labels:?} vs {want_labels:?}"));
            continue;
        }
        match (tag(&parsed, &Map::new()), c["tag"].get("error")) {
            (Err(_), Some(_)) => errors += 1,
            (Ok((parts, kind)), None) => {
                let want = c["tag"]["parts"].as_object().unwrap();
                let got: Vec<(&str, &str)> = parts.iter().map(|(l, v)| (l.as_str(), v.as_str())).collect();
                let want_parts: Vec<(&str, &str)> = want.iter().map(|(l, v)| (l.as_str(), v.as_str().unwrap())).collect();
                if got != want_parts || kind != c["tag"]["type"].as_str().unwrap() {
                    bad.push(format!("tag {input:?}: {got:?} {kind} vs {want_parts:?} {}", c["tag"]["type"]));
                }
            }
            (g, w) => bad.push(format!("tag {input:?}: {g:?} vs error {w:?}")),
        }
    }
    assert!(bad.is_empty(), "{} differences, first: {:#?}", bad.len(), &bad[..bad.len().min(5)]);
    assert_eq!(cases.len(), 3198);
    assert!(tokens > 24_000 && attr_checks > 300 && errors > 500, "{tokens} {attr_checks} {errors}");
}

#[test]
fn one_line_address() {
    let r = call(json!({ "id": 7, "address": "Apt 4B, 123 N. Main St., Springfield IL 62704" }));
    assert_eq!(r["id"], 7);
    let p = &r["parsed_address"];
    assert_eq!(p["parsed"], true);
    assert_eq!(p["type"], "Street Address");
    assert_eq!(
        p["parts"],
        json!({ "OccupancyType": "Apt", "OccupancyIdentifier": "4B", "AddressNumber": "123", "StreetNamePreDirectional": "N.",
                "StreetName": "Main", "StreetNamePostType": "St.", "PlaceName": "Springfield", "StateName": "IL", "ZipCode": "62704" })
    );
    // Keys come back in address order, as usaddress returns them.
    let keys: Vec<&String> = p["parts"].as_object().unwrap().keys().collect();
    assert_eq!(keys[0], "OccupancyType");
}

#[test]
fn po_box_and_intersection() {
    let r = call(json!({ "address": "P.O. Box 4411, Austin TX 78701" }));
    assert_eq!(r["parsed_address"]["type"], "PO Box");
    assert_eq!(r["parsed_address"]["parts"]["USPSBoxID"], "4411");
    let r = call(json!({ "address": "Broadway & W 42nd St, New York, NY" }));
    assert_eq!(r["parsed_address"]["type"], "Intersection");
    assert_eq!(r["parsed_address"]["parts"]["SecondStreetName"], "42nd");
}

#[test]
fn tag_mapping_and_tokens() {
    let r = call(json!({
        "full": "123 Main St, Boston MA 02108",
        "_options": { "field": "full", "into": "addr", "include_tokens": true,
                      "tag_mapping": { "AddressNumber": "line1", "StreetName": "line1", "StreetNamePostType": "line1", "PlaceName": "city", "StateName": "state", "ZipCode": "zip" } }
    }));
    assert_eq!(r["addr"]["parts"], json!({ "line1": "123 Main St", "city": "Boston", "state": "MA", "zip": "02108" }));
    assert_eq!(r["addr"]["tokens"][0], json!({ "token": "123", "label": "AddressNumber" }));
}

#[test]
fn repeated_label_is_reported_not_guessed() {
    let r = call(json!({ "address": "5418 RIVER RD LIBERTY GROVE RD NORTH WILKESBORO 28659" }));
    let p = &r["parsed_address"];
    assert_eq!(p["parsed"], false);
    assert_eq!(p["repeated_label"], "StreetName");
    assert_eq!(p["parts"], Value::Null);
    assert_eq!(p["tokens"].as_array().unwrap().len(), 9);
}

#[test]
fn must_not_parse_as_street_address() {
    // Plain text is not turned into a street address.
    let r = call(json!({ "address": "this is not an address at all" }));
    assert_ne!(r["parsed_address"]["type"], "Street Address");
    let r = call(json!({ "address": "   " }));
    assert_eq!(r["parsed_address"]["parsed"], false);
    assert_eq!(r["parsed_address"]["error"], "no address");
}

#[test]
fn batch_list() {
    let r = call(json!({
        "rows": [ { "id": 1, "address": "1600 Pennsylvania Ave NW, Washington, DC 20500" }, "PO BOX 123 ANYTOWN NY 10001-0001", { "id": 3 } ],
        "_options": { "list": "rows" }
    }));
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows[0]["parsed_address"]["parts"]["StateName"], "DC");
    assert_eq!(rows[1]["parsed_address"]["type"], "PO Box");
    assert_eq!(rows[2]["parsed_address"]["error"], "no address");
    assert_eq!(r["address_parser_summary"], json!({ "parsed": 2, "repeated_label": 0, "no_address": 1 }));
}

#[test]
fn errors() {
    assert_eq!(call(json!({ "street": "1 Main St" }))["ok"], false);
    assert_eq!(call(json!({ "address": "1 Main St", "_options": { "limit": 3 } }))["ok"], false);
    assert_eq!(call(json!({ "address": "1 Main St", "_options": { "tag_mapping": "x" } }))["ok"], false);
    assert_eq!(call(json!("text"))["ok"], false);
    assert_eq!(run(b"{bad")["ok"], false);
}

#[test]
fn model_shape() {
    let md = m();
    assert_eq!(md.labels.len(), 29);
    assert_eq!(md.attr_features.len(), 1270);
    assert_eq!(md.attr_features.iter().map(Vec::len).sum::<usize>() + md.trans.iter().filter(|w| **w != 0.0).count(), 2605);
}
