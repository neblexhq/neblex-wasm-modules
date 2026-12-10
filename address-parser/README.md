# address-parser

Splits a one-line US address into labeled parts: address number, street name and type, directionals, unit, PO box, city, state, ZIP and recipient. Use it when addresses arrive as one string (a remit-to line on an invoice, a web form, a spreadsheet column, an email signature) and the next system wants separate fields.

It gives the same results as the Python [usaddress](https://github.com/datamade/usaddress) library (0.5.16). It runs usaddress's own trained model (`model/usaddr.crfsuite`, MIT, included byte for byte), with a Rust port of usaddress's tokenizer, its token features and the CRFsuite tagger that labels each word. The labels are usaddress's, based on the United States Thoroughfare, Landmark, and Postal Address Data Standard.

It splits addresses; it does not check that an address exists or is deliverable. To format the parts USPS-style afterwards (Street → ST, Illinois → IL), pass them to [address-standardizer](../address-standardizer).

## Input

One record or an array of records with the address in one field:

```json
{ "vendor_id": "V-2210", "remit_to": "Attn: Accounts Payable, 500 W Georgia St Ste 1000, Vancouver WA 98660", "_options": { "field": "remit_to" } }
```

| `_options` key | Meaning | Default |
|---|---|---|
| `field` | The field with the address (a dotted path such as `vendor.address` works) | `"address"` |
| `into` | Where to write the result | `"parsed_address"` |
| `tag_mapping` | Your field name for each usaddress label, as in usaddress's `tag_mapping`. Labels mapped to the same name are joined | none |
| `include_tokens` | Also return every word with its label | `false` |
| `list` | Parse every item of this list field in one call (see below) | none |

## Output

```json
{
  "vendor_id": "V-2210",
  "remit_to": "Attn: Accounts Payable, 500 W Georgia St Ste 1000, Vancouver WA 98660",
  "parsed_address": {
    "parsed": true,
    "type": "Street Address",
    "parts": {
      "Recipient": "Attn: Accounts Payable",
      "AddressNumber": "500",
      "StreetNamePreDirectional": "W",
      "StreetName": "Georgia",
      "StreetNamePostType": "St",
      "OccupancyType": "Ste",
      "OccupancyIdentifier": "1000",
      "PlaceName": "Vancouver",
      "StateName": "WA",
      "ZipCode": "98660"
    }
  }
}
```

- `parts` keeps the address order. Commas and semicolons at the ends of a part are removed, as usaddress does.
- `type` is `Street Address`, `PO Box`, `Intersection` or `Ambiguous`. In an intersection the second street's labels start with `Second` (`SecondStreetName`).
- Labels: `AddressNumberPrefix`, `AddressNumber`, `AddressNumberSuffix`, `StreetNamePreModifier`, `StreetNamePreDirectional`, `StreetNamePreType`, `StreetName`, `StreetNamePostType`, `StreetNamePostDirectional`, `StreetNamePostModifier`, `SubaddressType`, `SubaddressIdentifier`, `BuildingName`, `OccupancyType`, `OccupancyIdentifier`, `CornerOf`, `LandmarkName`, `PlaceName`, `StateName`, `ZipCode`, `ZipPlus4`, `CountryName`, `USPSBoxType`, `USPSBoxID`, `USPSBoxGroupType`, `USPSBoxGroupID`, `IntersectionSeparator`, `Recipient`, `NotAddress`.

More results from the tests: `PO BOX 123 ANYTOWN NY 10001-0001` → `PO Box` with `USPSBoxType` "PO BOX", `USPSBoxID` "123", `ZipCode` "10001-0001"; `Broadway & W 42nd St, New York, NY` → `Intersection` with `StreetName` "Broadway", `SecondStreetNamePreDirectional` "W", `SecondStreetName` "42nd".

### When the parts can't be joined

If the same label shows up in two separate places, usaddress raises `RepeatedLabelError`. This module reports it instead of guessing, with every word and its label so you can route the record to a person:

```json
{
  "address": "5418 RIVER RD LIBERTY GROVE RD NORTH WILKESBORO 28659",
  "parsed_address": {
    "parsed": false, "type": null, "parts": null,
    "error": "the label StreetName appears in two separate places, so the parts can't be joined; check the tokens",
    "repeated_label": "StreetName",
    "tokens": [ { "token": "5418", "label": "AddressNumber" }, { "token": "RIVER", "label": "StreetName" }, "..." ]
  }
}
```

An empty or missing address gives `"parsed": false` with `"error": "no address"`.

### Your own field names

`tag_mapping` renames labels; labels mapped to the same name are joined in order:

```json
{ "full": "123 Main St, Boston MA 02108",
  "_options": { "field": "full", "into": "addr",
                "tag_mapping": { "AddressNumber": "line1", "StreetName": "line1", "StreetNamePostType": "line1", "PlaceName": "city", "StateName": "state", "ZipCode": "zip" } } }
```

gives `"addr": { "parsed": true, "type": "Street Address", "parts": { "line1": "123 Main St", "city": "Boston", "state": "MA", "zip": "02108" } }`.

### Many records in one call

With `list`, every item of that list is parsed (objects use `field`; plain strings are parsed as they are), and a summary is added:

```json
{ "rows": [ { "id": 1, "address": "1600 Pennsylvania Ave NW, Washington, DC 20500" }, "PO BOX 123 ANYTOWN NY 10001-0001" ], "_options": { "list": "rows" } }
```

adds `parsed_address` to each item and `"address_parser_summary": { "parsed": 2, "repeated_label": 0, "no_address": 0 }`.

## Use it in a Neblex flow

1. Download `address-parser.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `address-parser`.
3. Add a step that uses the module's **Run module** operation with the address field. Route on `parsed_address.parsed` and `parsed_address.type`: map the parts into your target fields, send `parsed: false` records to a person with a Form step, and pass the parts to address-standardizer if the target wants USPS formatting.

## Limits

- Results match Python usaddress 0.5.16: the tests compare 3,198 addresses (usaddress's held-out test sets, 1,000 synthetic OpenStreetMap addresses, the real addresses in usaddress's `unparseable.csv` and edge cases), with the same tokens, the same label for all 24,919 words, the same parts and type, the same 576 repeated-label cases, and the exact model attributes for the words of the first 50 addresses.
- The labels come from a statistical model trained on US addresses. It is usually right on ordinary addresses and can be wrong on unusual ones, exactly as usaddress is; check `parsed` and route doubtful records to a person.
- US addresses only. Other countries' addresses are split with US patterns.
- Word characters and digits follow Python's Unicode rules for letters, digits and numbers; a few combining marks in non-Latin scripts may be treated differently from Python.

## Build and test

```sh
../build.sh address-parser
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/reference.py` regenerates `test/reference.json` from Python usaddress, using the inputs in `test/inputs/` (from the usaddress repository, MIT). `test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.

`model/usaddr.crfsuite` is usaddress's trained model, copied unchanged from the usaddress 0.5.16 package (SHA-256 `37ea2e93ece3b9340b4da455839ded8bb11a6c6ecaccfc3c8f80ed922f5065d9`); its license is in `model/LICENSE-usaddress`.
