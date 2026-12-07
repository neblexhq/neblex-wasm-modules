//! Neblex sandboxed module: read a phone number in any common format and tell what it is: valid
//! or not under its country's numbering plan, the country it belongs to, its type (mobile,
//! landline, toll-free, premium rate, VoIP...), its extension, and E.164, international,
//! national and tel: formats. Rules come from Google's libphonenumber metadata.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the fields.

use phonenumber::{country, Mode, PhoneNumber, Type};
use serde_json::{json, Map, Value};
use std::str::FromStr;

#[no_mangle]
pub extern "C" fn alloc(len: i32) -> i32 {
    let mut buf: Vec<u8> = Vec::with_capacity(len.max(0) as usize);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr as i32
}

#[no_mangle]
pub extern "C" fn invoke(ptr: i32, len: i32) -> i64 {
    let input = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let out = run(input);
    let out = serde_json::to_vec(&out).unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"serialize\"}".to_vec()).leak();
    ((out.as_ptr() as i64) << 32) | (out.len() as i64)
}

pub fn run(input: &[u8]) -> Value {
    match serde_json::from_slice::<Value>(input) {
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(check_record).collect()),
        Ok(v) => check_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

/// Snake-case name of a number type ("mobile", "fixed_line_or_mobile", "toll_free").
pub fn type_name(t: Type) -> &'static str {
    match t {
        Type::FixedLine => "fixed_line",
        Type::Mobile => "mobile",
        Type::FixedLineOrMobile => "fixed_line_or_mobile",
        Type::TollFree => "toll_free",
        Type::PremiumRate => "premium_rate",
        Type::SharedCost => "shared_cost",
        Type::PersonalNumber => "personal",
        Type::Voip => "voip",
        Type::Pager => "pager",
        Type::Uan => "uan",
        Type::Emergency => "emergency",
        Type::Voicemail => "voicemail",
        Type::ShortCode => "short_code",
        Type::StandardRate => "standard_rate",
        Type::Carrier => "carrier",
        Type::NoInternational => "no_international",
        Type::Unknown => "unknown",
    }
}

/// Parses `text` with `region` ("US", "GB"...) as the country for numbers without a "+" or
/// international prefix, and describes it ("(415) 555-2671", US -> e164 "+14155552671").
pub fn describe(text: &str, region: Option<country::Id>) -> Map<String, Value> {
    let mut o = Map::new();
    let digits = text.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    if digits == 0 {
        o.insert("valid".into(), json!(false));
        o.insert("reason".into(), json!("empty"));
        return o;
    }
    let n: PhoneNumber = match phonenumber::parse(region, text) {
        Ok(n) => n,
        Err(e) => {
            let reason = match e {
                phonenumber::ParseError::InvalidCountryCode if region.is_none() && !text.trim_start().starts_with('+') => {
                    "no country: add a + and country code, or set _options.region".to_owned()
                }
                other => other.to_string(),
            };
            o.insert("valid".into(), json!(false));
            o.insert("reason".into(), json!(reason));
            return o;
        }
    };
    let valid = n.is_valid();
    let db = &*phonenumber::metadata::DATABASE;
    let fmt = |m: Mode| n.format().mode(m).to_string();
    o.insert("valid".into(), json!(valid));
    if !valid {
        o.insert("reason".into(), json!("not a valid number under the country's numbering plan"));
    }
    o.insert("e164".into(), json!(fmt(Mode::E164)));
    o.insert("international".into(), json!(fmt(Mode::International)));
    o.insert("national".into(), json!(fmt(Mode::National)));
    o.insert("rfc3966".into(), json!(fmt(Mode::Rfc3966)));
    o.insert("country_code".into(), json!(n.code().value()));
    o.insert("region".into(), json!(n.country().id().map(|c| c.as_ref().to_owned())));
    o.insert("type".into(), json!(if valid { type_name(n.number_type(db)) } else { "unknown" }));
    o.insert("extension".into(), json!(n.extension().map(|e| e.to_string())));
    o
}

mod area_codes;

struct Opts {
    field: String,
    into: String,
    region: Option<country::Id>,
    country_field: Option<String>,
    address_fields: Vec<String>,
    list: Option<String>,
}

fn parse_region(r: &str) -> Result<Option<country::Id>, String> {
    let r = r.trim().to_uppercase();
    if r.is_empty() {
        return Ok(None);
    }
    country::Id::from_str(&r).map(Some).map_err(|_| format!("unknown region '{r}': use a two-letter country code such as US or GB"))
}

fn opts(opt: &Value) -> Result<Opts, String> {
    let s = |k: &str| opt.get(k).and_then(Value::as_str).map(str::to_owned);
    Ok(Opts {
        field: s("field").unwrap_or_else(|| "phone".into()),
        into: s("into").unwrap_or_else(|| "phone_info".into()),
        region: match opt.get("region").and_then(Value::as_str) {
            Some(r) => parse_region(r)?,
            None => None,
        },
        country_field: s("country_field"),
        address_fields: match opt.get("address_fields") {
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect(),
            Some(Value::String(f)) => vec![f.clone()],
            _ => Vec::new(),
        },
        list: s("list"),
    })
}

/// Reads `_options.field` (default `phone`) and adds `phone_info` (or `_options.into`);
/// `_options.region` is the country for numbers written without a "+". The country can also come
/// from each record's address (`country_field`, `address_fields`). With `_options.list`, the named
/// field holds many records (or numbers) and they are all checked in one call.
fn check_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match opts(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    if let Some(list) = &opt.list {
        let Some(Value::Array(items)) = m.remove(list) else {
            return fail(m, format!("field '{list}' is not a list"));
        };
        let out: Vec<Value> = items
            .into_iter()
            .map(|item| match item {
                Value::Object(o) => check_one(o, &opt),
                Value::String(t) => Value::Object(describe_in(&t, opt.region, None)),
                Value::Number(n) => Value::Object(describe_in(&n.to_string(), opt.region, None)),
                _ => json!({ "valid": false, "reason": "empty" }),
            })
            .collect();
        m.insert(list.clone(), Value::Array(out));
        m.insert("ok".into(), json!(true));
        return Value::Object(m);
    }
    check_one(m, &opt)
}

fn check_one(mut m: Map<String, Value>, opt: &Opts) -> Value {
    // Where the default country comes from: the record's country field, its address, or `region`.
    let mut source = if opt.region.is_some() { Some("default") } else { None };
    let mut region = opt.region;
    let mut state: Option<(&'static str, &'static str)> = None;
    if let Some(cf) = &opt.country_field {
        if let Some(id) = m.get(cf).and_then(Value::as_str).and_then(region_from_value) {
            region = Some(id);
            source = Some("country_field");
        }
    }
    if !opt.address_fields.is_empty() {
        let addr: Vec<String> = opt.address_fields.iter().filter_map(|f| m.get(f).and_then(Value::as_str).map(str::to_owned)).collect();
        let (c, st) = address_region(&addr.join(", "));
        if source != Some("country_field") {
            if let Some(id) = c.and_then(|c| country::Id::from_str(c).ok()) {
                region = Some(id);
                source = Some("address");
            }
        }
        state = st;
    }
    let text = match m.get(&opt.field) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(a)) => {
            // Several numbers in one field: one result each, in the same order.
            let infos: Vec<Value> = a
                .iter()
                .map(|x| match x {
                    Value::String(t) => Value::Object(with_source(describe_in(t, region, state), t, source)),
                    Value::Number(n) => Value::Object(with_source(describe_in(&n.to_string(), region, state), &n.to_string(), source)),
                    _ => json!({ "valid": false, "reason": "empty" }),
                })
                .collect();
            m.insert(opt.into.clone(), Value::Array(infos));
            m.insert("ok".into(), json!(true));
            return Value::Object(m);
        }
        Some(Value::Null) | None => {
            m.insert(opt.into.clone(), json!({ "valid": false, "reason": "empty" }));
            m.insert("ok".into(), json!(true));
            return Value::Object(m);
        }
        Some(_) => return fail(m, format!("field '{}' is not text", opt.field)),
    };
    let info = with_source(describe_in(&text, region, state), &text, source);
    m.insert(opt.into.clone(), Value::Object(info));
    m.insert("ok".into(), json!(true));
    Value::Object(m)
}

fn has_own_country(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with('+') || t.starts_with("00") || t.starts_with("011")
}

fn with_source(mut info: Map<String, Value>, text: &str, source: Option<&str>) -> Map<String, Value> {
    let src = if has_own_country(text) { Some("number") } else { source };
    info.insert("region_source".into(), json!(src));
    info
}

/// Like `describe`, and for a 7-digit US or Canadian number with no area code, uses the state or
/// province from the address: the only area code there is filled in (`area_code_inferred`), or the
/// candidates are listed (`area_code_candidates`) and the number is left invalid.
fn describe_in(text: &str, region: Option<country::Id>, state: Option<(&'static str, &'static str)>) -> Map<String, Value> {
    let main = text.split(|c: char| c == 'x' || c == 'X' || c == '#').next().unwrap_or(text);
    let main = main.split("ext").next().unwrap_or(main);
    let digits: String = main.chars().filter(char::is_ascii_digit).collect();
    let nanp = matches!(region.map(|r| r.as_ref().to_owned()).as_deref(), Some("US") | Some("CA"));
    if nanp && digits.len() == 7 && !has_own_country(text) {
        let candidates: Vec<u16> = match state {
            Some((c, st)) => area_codes::AREA_CODES.iter().filter(|(cc, s, _)| *cc == c && *s == st).flat_map(|(_, _, codes)| codes.iter().copied()).collect(),
            None => Vec::new(),
        };
        if candidates.len() == 1 {
            let rest = &text[main.len()..];
            let full = format!("({}) {}-{}{}", candidates[0], &digits[..3], &digits[3..], if rest.is_empty() { String::new() } else { format!(" {rest}") });
            let mut o = describe(&full, region);
            o.insert("area_code_inferred".into(), json!(candidates[0].to_string()));
            return o;
        }
        // Without an area code the formatted numbers would be wrong, so they are left out.
        let mut o = Map::new();
        o.insert("valid".into(), json!(false));
        o.insert("country_code".into(), json!(1));
        o.insert("region".into(), json!(state.map(|(c, _)| c).or(region.map(|r| if r.as_ref() == "CA" { "CA" } else { "US" }))));
        o.insert("type".into(), json!("unknown"));
        let ext: String = text[main.len()..].chars().filter(char::is_ascii_digit).collect();
        o.insert("extension".into(), if ext.is_empty() { Value::Null } else { json!(ext) });
        if candidates.is_empty() {
            o.insert("reason".into(), json!("missing area code: add it, or give the state or province in address_fields"));
        } else {
            o.insert("reason".into(), json!(format!("missing area code: {} has {} area codes", state.map(|s| s.1).unwrap_or(""), candidates.len())));
            o.insert("area_code_candidates".into(), json!(candidates.iter().map(|c| c.to_string()).collect::<Vec<_>>()));
        }
        return o;
    }
    describe(text, region)
}

// ---------- countries and addresses ----------

const COUNTRY_NAMES: &[(&str, &[&str])] = &[
    ("US", &["USA", "U.S.", "U.S.A.", "UNITED STATES", "UNITED STATES OF AMERICA", "AMERICA"]),
    ("CA", &["CAN", "CANADA"]),
    ("MX", &["MEX", "MEXICO", "MÉXICO"]),
    ("GB", &["UK", "U.K.", "GBR", "UNITED KINGDOM", "GREAT BRITAIN", "ENGLAND", "SCOTLAND", "WALES", "NORTHERN IRELAND"]),
    ("IE", &["IRL", "IRELAND"]),
    ("DE", &["DEU", "GERMANY", "DEUTSCHLAND"]),
    ("FR", &["FRA", "FRANCE"]),
    ("ES", &["ESP", "SPAIN", "ESPAÑA", "ESPANA"]),
    ("PT", &["PRT", "PORTUGAL"]),
    ("IT", &["ITA", "ITALY", "ITALIA"]),
    ("NL", &["NLD", "NETHERLANDS", "THE NETHERLANDS", "HOLLAND", "NEDERLAND"]),
    ("BE", &["BEL", "BELGIUM", "BELGIË", "BELGIQUE"]),
    ("LU", &["LUX", "LUXEMBOURG"]),
    ("CH", &["CHE", "SWITZERLAND", "SCHWEIZ", "SUISSE"]),
    ("AT", &["AUT", "AUSTRIA", "ÖSTERREICH", "OSTERREICH"]),
    ("DK", &["DNK", "DENMARK", "DANMARK"]),
    ("SE", &["SWE", "SWEDEN", "SVERIGE"]),
    ("NO", &["NOR", "NORWAY", "NORGE"]),
    ("FI", &["FIN", "FINLAND", "SUOMI"]),
    ("IS", &["ISL", "ICELAND"]),
    ("PL", &["POL", "POLAND", "POLSKA"]),
    ("CZ", &["CZE", "CZECHIA", "CZECH REPUBLIC"]),
    ("SK", &["SVK", "SLOVAKIA"]),
    ("HU", &["HUN", "HUNGARY", "MAGYARORSZÁG"]),
    ("RO", &["ROU", "ROMANIA"]),
    ("BG", &["BGR", "BULGARIA"]),
    ("GR", &["GRC", "GREECE"]),
    ("HR", &["HRV", "CROATIA"]),
    ("SI", &["SVN", "SLOVENIA"]),
    ("EE", &["EST", "ESTONIA"]),
    ("LV", &["LVA", "LATVIA"]),
    ("LT", &["LTU", "LITHUANIA"]),
    ("UA", &["UKR", "UKRAINE"]),
    ("TR", &["TUR", "TURKEY", "TÜRKIYE", "TURKIYE"]),
    ("IL", &["ISR", "ISRAEL"]),
    ("AE", &["ARE", "UAE", "UNITED ARAB EMIRATES"]),
    ("SA", &["SAU", "SAUDI ARABIA"]),
    ("IN", &["IND", "INDIA"]),
    ("PK", &["PAK", "PAKISTAN"]),
    ("SG", &["SGP", "SINGAPORE"]),
    ("MY", &["MYS", "MALAYSIA"]),
    ("PH", &["PHL", "PHILIPPINES"]),
    ("ID", &["IDN", "INDONESIA"]),
    ("TH", &["THA", "THAILAND"]),
    ("VN", &["VNM", "VIETNAM", "VIET NAM"]),
    ("JP", &["JPN", "JAPAN"]),
    ("KR", &["KOR", "SOUTH KOREA", "KOREA", "REPUBLIC OF KOREA"]),
    ("TW", &["TWN", "TAIWAN"]),
    ("HK", &["HKG", "HONG KONG"]),
    ("AU", &["AUS", "AUSTRALIA"]),
    ("NZ", &["NZL", "NEW ZEALAND"]),
    ("BR", &["BRA", "BRAZIL", "BRASIL"]),
    ("AR", &["ARG", "ARGENTINA"]),
    ("CL", &["CHL", "CHILE"]),
    ("CO", &["COL", "COLOMBIA"]),
    ("PE", &["PER", "PERU", "PERÚ"]),
    ("UY", &["URY", "URUGUAY"]),
    ("EC", &["ECU", "ECUADOR"]),
    ("CR", &["CRI", "COSTA RICA"]),
    ("PA", &["PAN", "PANAMA", "PANAMÁ"]),
    ("GT", &["GTM", "GUATEMALA"]),
    ("DO", &["DOM", "DOMINICAN REPUBLIC"]),
    ("PR", &["PRI", "PUERTO RICO"]),
    ("ZA", &["ZAF", "SOUTH AFRICA"]),
    ("NG", &["NGA", "NIGERIA"]),
    ("KE", &["KEN", "KENYA"]),
    ("EG", &["EGY", "EGYPT"]),
    ("MA", &["MAR", "MOROCCO"]),
];

const US_STATES: &[(&str, &str)] = &[
    ("ALABAMA", "AL"), ("ALASKA", "AK"), ("ARIZONA", "AZ"), ("ARKANSAS", "AR"), ("CALIFORNIA", "CA"), ("COLORADO", "CO"), ("CONNECTICUT", "CT"),
    ("DELAWARE", "DE"), ("DISTRICT OF COLUMBIA", "DC"), ("FLORIDA", "FL"), ("GEORGIA", "GA"), ("HAWAII", "HI"), ("IDAHO", "ID"), ("ILLINOIS", "IL"),
    ("INDIANA", "IN"), ("IOWA", "IA"), ("KANSAS", "KS"), ("KENTUCKY", "KY"), ("LOUISIANA", "LA"), ("MAINE", "ME"), ("MARYLAND", "MD"),
    ("MASSACHUSETTS", "MA"), ("MICHIGAN", "MI"), ("MINNESOTA", "MN"), ("MISSISSIPPI", "MS"), ("MISSOURI", "MO"), ("MONTANA", "MT"),
    ("NEBRASKA", "NE"), ("NEVADA", "NV"), ("NEW HAMPSHIRE", "NH"), ("NEW JERSEY", "NJ"), ("NEW MEXICO", "NM"), ("NEW YORK", "NY"),
    ("NORTH CAROLINA", "NC"), ("NORTH DAKOTA", "ND"), ("OHIO", "OH"), ("OKLAHOMA", "OK"), ("OREGON", "OR"), ("PENNSYLVANIA", "PA"),
    ("RHODE ISLAND", "RI"), ("SOUTH CAROLINA", "SC"), ("SOUTH DAKOTA", "SD"), ("TENNESSEE", "TN"), ("TEXAS", "TX"), ("UTAH", "UT"),
    ("VERMONT", "VT"), ("VIRGINIA", "VA"), ("WASHINGTON", "WA"), ("WEST VIRGINIA", "WV"), ("WISCONSIN", "WI"), ("WYOMING", "WY"),
];
const PROVINCES: &[(&str, &str)] = &[
    ("ALBERTA", "AB"), ("BRITISH COLUMBIA", "BC"), ("MANITOBA", "MB"), ("NEW BRUNSWICK", "NB"), ("NEWFOUNDLAND AND LABRADOR", "NL"), ("NEWFOUNDLAND", "NL"),
    ("NOVA SCOTIA", "NS"), ("NORTHWEST TERRITORIES", "NT"), ("NUNAVUT", "NU"), ("ONTARIO", "ON"), ("PRINCE EDWARD ISLAND", "PE"),
    ("QUEBEC", "QC"), ("QUÉBEC", "QC"), ("SASKATCHEWAN", "SK"), ("YUKON", "YT"),
];
// US territories with their own country codes in the numbering data.
const TERRITORIES: &[(&str, &str)] = &[("PUERTO RICO", "PR"), ("GUAM", "GU"), ("VIRGIN ISLANDS", "VI"), ("US VIRGIN ISLANDS", "VI"), ("AMERICAN SAMOA", "AS"), ("NORTHERN MARIANA ISLANDS", "MP")];

fn norm(s: &str) -> String {
    s.trim().trim_end_matches('.').to_uppercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// ISO 3166 alpha-2 code from an alpha-3 code ("DEU") or an English or local name ("Germany", "Deutschland").
/// Two-letter codes are read directly by `region_from_value`.
fn country_from_name(raw: &str) -> Option<&'static str> {
    let k = norm(raw);
    COUNTRY_NAMES.iter().find(|(_, names)| names.contains(&k.as_str())).map(|(c, _)| *c)
        .or_else(|| TERRITORIES.iter().find(|(n, _)| *n == k).map(|(_, c)| *c))
}

/// A country field's value: a two-letter code ("jp", "GB", "UK") or a name or three-letter code.
fn region_from_value(v: &str) -> Option<country::Id> {
    let k = norm(v);
    let k = if k == "UK" { "GB".to_owned() } else { k };
    if k.len() == 2 {
        return country::Id::from_str(&k).ok();
    }
    country_from_name(&k).and_then(|c| country::Id::from_str(c).ok())
}

/// First letter of a Canadian postal code -> province.
fn province_from_postal(c: char) -> Option<&'static str> {
    Some(match c {
        'A' => "NL", 'B' => "NS", 'C' => "PE", 'E' => "NB", 'G' | 'H' | 'J' => "QC", 'K' | 'L' | 'M' | 'N' | 'P' => "ON",
        'R' => "MB", 'S' => "SK", 'T' => "AB", 'V' => "BC", 'X' => "NT", 'Y' => "YT",
        _ => return None,
    })
}

fn ca_postal(s: &str) -> Option<char> {
    let c: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    for w in c.windows(6) {
        if w[0].is_ascii_uppercase() && w[1].is_ascii_digit() && w[2].is_ascii_uppercase() && w[3].is_ascii_digit() && w[4].is_ascii_uppercase() && w[5].is_ascii_digit() {
            return Some(w[0]);
        }
    }
    None
}

/// Country and (for the US and Canada) state or province from a free-text address:
/// "Anchorage, AK 99501", "Halifax NS B3H 1A1, Canada", "10115 Berlin, Germany".
fn address_region(addr: &str) -> (Option<&'static str>, Option<(&'static str, &'static str)>) {
    let up = norm(addr);
    let segs: Vec<String> = up.split([',', '\n', ';']).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    // An explicit country name in any segment (last one first).
    let mut country: Option<&'static str> = None;
    for s in segs.iter().rev() {
        if s.len() > 2 {
            if let Some(c) = country_from_name(s) {
                country = Some(c);
                break;
            }
        }
    }
    let postal = ca_postal(&up);
    // State or province: "AK 99501", "NS B3H 1A1", "Alaska", "Nova Scotia".
    let mut state: Option<(&'static str, &'static str)> = None;
    for s in segs.iter().rev() {
        let first = s.split(' ').next().unwrap_or("");
        let rest_zip = s[first.len()..].trim();
        let zipish = rest_zip.is_empty() || rest_zip.chars().all(|c| c.is_ascii_digit() || c == '-') || ca_postal(rest_zip).is_some();
        if first.len() == 2 && zipish {
            if postal.is_some() || country == Some("CA") {
                if let Some((_, p)) = PROVINCES.iter().find(|(_, p)| *p == first) {
                    state = Some(("CA", p));
                    break;
                }
            }
            if country.is_none() || country == Some("US") {
                if let Some((_, st)) = US_STATES.iter().find(|(_, st)| *st == first) {
                    state = Some(("US", st));
                    break;
                }
            }
        }
        let name = s.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-' || c == ' ');
        if let Some((_, st)) = US_STATES.iter().find(|(n, _)| *n == name) {
            state = Some(("US", st));
            break;
        }
        if let Some((_, p)) = PROVINCES.iter().find(|(n, _)| *n == name) {
            state = Some(("CA", p));
            break;
        }
    }
    if state.is_none() {
        if let Some(c) = postal.filter(|_| country.is_none() || country == Some("CA")) {
            state = province_from_postal(c).map(|p| ("CA", p));
        }
    }
    if country.is_none() {
        country = state.map(|(c, _)| c).or_else(|| {
            // A bare 5-digit ZIP (or ZIP+4) at the end of a US-style address.
            let last = segs.last().map(String::as_str).unwrap_or("");
            let tail = last.rsplit(' ').next().unwrap_or("");
            (tail.len() == 5 && tail.chars().all(|c| c.is_ascii_digit()) || tail.len() == 10 && tail.as_bytes()[5] == b'-' && segs.len() >= 2).then_some("US")
        });
    }
    (country, state)
}

fn fail(mut m: Map<String, Value>, error: String) -> Value {
    m.insert("ok".into(), json!(false));
    m.insert("error".into(), json!(error));
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(serde_json::to_vec(&v).unwrap().as_slice())
    }
    fn info(phone: &str, region: &str) -> Value {
        go(json!({ "phone": phone, "_options": { "region": region } }))["phone_info"].clone()
    }

    #[test]
    fn formats_and_regions() {
        let us = info("(415) 555-2671", "US");
        assert_eq!(us["valid"], json!(true));
        assert_eq!(us["e164"], json!("+14155552671"));
        assert_eq!(us["international"], json!("+1 415-555-2671"));
        assert_eq!(us["national"], json!("(415) 555-2671"));
        assert_eq!(us["rfc3966"], json!("tel:+1-415-555-2671"));
        assert_eq!(us["country_code"], json!(1));
        assert_eq!(us["region"], json!("US"));
        assert_eq!(us["type"], json!("fixed_line_or_mobile"));
        // Canada shares +1: the area code decides the region.
        assert_eq!(info("+1 416 555 0199", "US")["region"], json!("CA"));
        let gb = info("020 7946 0958", "GB");
        assert_eq!(gb["e164"], json!("+442079460958"));
        assert_eq!(gb["national"], json!("020 7946 0958"));
        assert_eq!(gb["type"], json!("fixed_line"));
        // The region option is only a default: a + number keeps its own country.
        assert_eq!(info("+49 30 1234567", "US")["region"], json!("DE"));
        assert_eq!(info("0049 30 1234567", "GB")["region"], json!("DE"));
    }

    #[test]
    fn types() {
        assert_eq!(info("+44 7400 123456", "")["type"], json!("mobile"));
        // +44 7911 is a Guernsey range in the numbering data.
        assert_eq!(info("+44 7911 123456", "")["region"], json!("GG"));
        assert_eq!(info("+49 151 23456789", "")["type"], json!("mobile"));
        assert_eq!(info("+33 6 12 34 56 78", "")["type"], json!("mobile"));
        assert_eq!(info("+61 412 345 678", "")["type"], json!("mobile"));
        assert_eq!(info("1-800-FLOWERS", "US")["type"], json!("toll_free"));
        assert_eq!(info("1-800-FLOWERS", "US")["e164"], json!("+18003569377"));
        assert_eq!(info("0800 123 4567", "GB")["type"], json!("toll_free"));
        assert_eq!(info("+1 900 555 0100", "")["type"], json!("premium_rate"));
        assert_eq!(info("+44 56 1234 5678", "")["type"], json!("voip"));
    }

    #[test]
    fn extensions() {
        let a = info("+61 2 9374 4000 ext 12", "");
        assert_eq!(a["valid"], json!(true));
        assert_eq!(a["extension"], json!("12"));
        assert_eq!(a["e164"], json!("+61293744000"));
        assert_eq!(info("(212) 555-0123 x305", "US")["extension"], json!("305"));
        assert_eq!(info("+44 20 7946 0958", "")["extension"], Value::Null);
    }

    #[test]
    fn must_not_match() {
        // Area codes never start with 1, too long, too short, letters only.
        let bad = info("+1 123 456 7890", "");
        assert_eq!(bad["valid"], json!(false));
        assert_eq!(bad["type"], json!("unknown"));
        assert_eq!(info("+1 212 555 012345", "")["valid"], json!(false));
        assert_eq!(info("12345", "US")["valid"], json!(false));
        assert_eq!(info("call me", "US")["valid"], json!(false));
        assert_eq!(info("", "US")["reason"], json!("empty"));
        // No + and no region: it can't be placed.
        let r = go(json!({ "phone": "020 7946 0958" }));
        assert_eq!(r["ok"], json!(true));
        assert_eq!(r["phone_info"]["valid"], json!(false));
        assert!(r["phone_info"]["reason"].as_str().unwrap().contains("region"), "{r}");
    }

    #[test]
    fn options_and_input_handling() {
        let r = go(json!({ "mobile": "07400 123456", "_options": { "field": "mobile", "into": "m", "region": "gb" } }));
        assert_eq!(r["m"]["e164"], json!("+447400123456"));
        assert_eq!(r["mobile"], json!("07400 123456"));
        assert_eq!(go(json!({ "phone": 4155552671u64, "_options": { "region": "US" } }))["phone_info"]["valid"], json!(true));
        assert_eq!(go(json!({ "phone": null }))["phone_info"]["reason"], json!("empty"));
        assert_eq!(go(json!({ "name": "no phone" }))["ok"], json!(true));
        assert_eq!(go(json!({ "phone": "1", "_options": { "region": "XX" } }))["ok"], json!(false));
        assert_eq!(go(json!({ "phone": [true] }))["phone_info"][0]["reason"], json!("empty"));
        assert_eq!(go(json!("text"))["ok"], json!(false));
        assert_eq!(run(b"nope")["ok"], json!(false));
        let r = go(json!([{ "phone": "+44 7400 123456" }, { "phone": "+33 1 23 45 67 89" }]));
        assert_eq!(r[0]["phone_info"]["region"], json!("GB"));
        assert_eq!(r[1]["phone_info"]["region"], json!("FR"));
    }

    #[test]
    fn region_from_country_field_and_address() {
        let r = go(json!({ "phone": "030 1234567", "country": "Germany", "_options": { "country_field": "country", "region": "US" } }));
        assert_eq!(r["phone_info"]["e164"], json!("+49301234567"));
        assert_eq!(r["phone_info"]["region_source"], json!("country_field"));
        let r = go(json!({ "phone": "020 7946 0958", "address": "221B Baker St, London NW1 6XE, United Kingdom", "_options": { "address_fields": ["address"], "region": "US" } }));
        assert_eq!(r["phone_info"]["region"], json!("GB"));
        assert_eq!(r["phone_info"]["region_source"], json!("address"));
        // A + number keeps its own country.
        let r = go(json!({ "phone": "+33 1 23 45 67 89", "address": "Austin, TX 78701", "_options": { "address_fields": ["address"] } }));
        assert_eq!(r["phone_info"]["region"], json!("FR"));
        assert_eq!(r["phone_info"]["region_source"], json!("number"));
        // A US address with no country named.
        let r = go(json!({ "phone": "(512) 555-0142", "street": "500 Congress Ave", "city": "Austin, TX 78701", "_options": { "address_fields": ["street", "city"] } }));
        assert_eq!(r["phone_info"]["e164"], json!("+15125550142"));
        assert_eq!(r["phone_info"]["region_source"], json!("address"));
        // Unknown country name: falls back to region.
        let r = go(json!({ "phone": "(512) 555-0142", "country": "Atlantis", "_options": { "country_field": "country", "region": "US" } }));
        assert_eq!(r["phone_info"]["region_source"], json!("default"));
    }

    #[test]
    fn missing_area_code() {
        // Alaska has one area code: it is filled in.
        let r = go(json!({ "phone": "555-0142 x12", "address": "Anchorage, AK 99501", "_options": { "address_fields": ["address"] } }));
        let p = &r["phone_info"];
        assert_eq!(p["area_code_inferred"], json!("907"), "{r}");
        assert_eq!(p["e164"], json!("+19075550142"));
        assert_eq!(p["extension"], json!("12"));
        // Nova Scotia (from the postal code) shares 902 and 782 with PEI: candidates, never a guess.
        let r = go(json!({ "phone": "555 0142", "address": "1 Spring Garden Rd, Halifax B3H 1A1", "_options": { "address_fields": ["address"] } }));
        let p = &r["phone_info"];
        assert_eq!(p["valid"], json!(false));
        assert_eq!(p["area_code_candidates"], json!(["782", "902"]), "{r}");
        assert_eq!(p["region"], json!("CA"));
        assert!(p.get("e164").is_none(), "{r}");
        assert_eq!(p["region_source"], json!("address"));
        // No state known.
        let r = go(json!({ "phone": "555-0142", "_options": { "region": "US" } }));
        assert!(r["phone_info"]["reason"].as_str().unwrap().starts_with("missing area code"), "{r}");
        // A full 10-digit number is never changed.
        let r = go(json!({ "phone": "(212) 555-0123", "address": "Anchorage, AK", "_options": { "address_fields": ["address"] } }));
        assert_eq!(r["phone_info"]["e164"], json!("+12125550123"));
        assert!(r["phone_info"].get("area_code_inferred").is_none());
    }

    #[test]
    fn batch_mode() {
        let r = go(json!({
            "batch": 1,
            "contacts": [
                { "id": 1, "phone": "(415) 555-2671", "country": "US" },
                { "id": 2, "phone": "07400 123456", "country": "United Kingdom" },
                "+49 30 1234567",
                null
            ],
            "_options": { "list": "contacts", "country_field": "country" }
        }));
        let c = &r["contacts"];
        assert_eq!(c[0]["phone_info"]["e164"], json!("+14155552671"));
        assert_eq!(c[0]["id"], json!(1));
        assert_eq!(c[1]["phone_info"]["e164"], json!("+447400123456"));
        assert_eq!(c[2]["e164"], json!("+49301234567"));
        assert_eq!(c[3]["reason"], json!("empty"));
        assert_eq!(r["batch"], json!(1));
        // A list of numbers in the phone field itself.
        let r = go(json!({ "phone": ["(415) 555-2671", "+44 7400 123456"], "_options": { "region": "US" } }));
        assert_eq!(r["phone_info"][1]["region"], json!("GB"));
        assert_eq!(go(json!({ "contacts": 5, "_options": { "list": "contacts" } }))["ok"], json!(false));
    }

    #[test]
    fn address_parsing() {
        assert_eq!(address_region("Halifax NS B3H 1A1"), (Some("CA"), Some(("CA", "NS"))));
        assert_eq!(address_region("San Francisco, CA 94107"), (Some("US"), Some(("US", "CA"))));
        assert_eq!(address_region("Toronto, ON, Canada"), (Some("CA"), Some(("CA", "ON"))));
        assert_eq!(address_region("Paris, France"), (Some("FR"), None));
        assert_eq!(address_region("Boise, Idaho"), (Some("US"), Some(("US", "ID"))));
        assert_eq!(address_region("Unit 5, 12 Main Street"), (None, None));
        assert_eq!(country_from_name("deu"), Some("DE"));
        assert_eq!(region_from_value("jp").map(|r| r.as_ref().to_owned()), Some("JP".to_owned()));
        assert_eq!(region_from_value("uk").map(|r| r.as_ref().to_owned()), Some("GB".to_owned()));
    }
}
