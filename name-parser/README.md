# name-parser

Splits a person's or company's name into labeled parts: title, given name, middle name or initial, surname, suffix, nickname, the second person of a couple, and for companies the name, the "& Co." part, the legal type (Inc., LLC, GmbH) and more. It also says whether the string is a person, a household (two people) or a corporation. Use it when names arrive as one string (a CRM contact, a donor list, a payee on an invoice, a spreadsheet column) and the next system wants first and last name in separate fields, or needs to tell people from companies.

It gives the same results as the Python [probablepeople](https://github.com/datamade/probablepeople) library (0.5.6). It runs probablepeople's own trained models (`model/*.crfsuite`, MIT, included byte for byte) with a Rust port of probablepeople's tokenizer, its token features, its tables of first names and surnames, the Double Metaphone codes it uses (DoubleMetaphone 1.2) and the CRFsuite tagger that labels each word.

It splits names; it does not check that a person or company exists.

## Input

One record or an array of records with the name in one field:

```json
{ "customer_id": "C-118", "contact": "Dr. Robert \"Bob\" A. Smith Jr.", "_options": { "field": "contact" } }
```

| `_options` key | Meaning | Default |
|---|---|---|
| `field` or `fields` | The field with the name (a dotted path such as `vendor.contact` works), or a list of fields to parse each of them | `"name"` |
| `into` | Where to write the result | `"parsed_name"` |
| `type` | Which of probablepeople's models to use: `"generic"` (people and companies), `"person"` or `"company"`, as in `probablepeople.tag(name, type=...)` | `"generic"` |
| `include_tokens` | Also return every word with its label | `false` |
| `list` | Parse every item of this list field in one call (see below) | none |

## Output

```json
{
  "customer_id": "C-118",
  "contact": "Dr. Robert \"Bob\" A. Smith Jr.",
  "parsed_name": {
    "parsed": true,
    "type": "Person",
    "parts": {
      "PrefixOther": "Dr.",
      "GivenName": "Robert",
      "Nickname": "\"Bob\"",
      "MiddleInitial": "A.",
      "Surname": "Smith",
      "SuffixGenerational": "Jr."
    }
  }
}
```

- `parts` keeps the name order. Commas, semicolons and spaces at the ends of a part are removed, as probablepeople does; other punctuation (the periods of `Dr.`, the quotes around a nickname) is kept.
- `type` is `Person`, `Household` (the name has an `And`, such as "John & Jane Smith") or `Corporation` (it has a `CorporationName` or `ShortForm`).
- Labels: `PrefixMarital`, `PrefixOther`, `GivenName`, `FirstInitial`, `MiddleName`, `MiddleInitial`, `Surname`, `LastInitial`, `SuffixGenerational`, `SuffixOther`, `Nickname`, `And`, `CorporationName`, `CorporationNameOrganization`, `CorporationNameAndCompany`, `CorporationNameBranchType`, `CorporationNameBranchIdentifier`, `CorporationCommitteeType`, `CorporationLegalType`, `ShortForm`, `ProxyFor`, `AKA`. After `And`, a label that was already used starts with `Second` (`SecondGivenName`); after `AKA` with `Other`; after `ProxyFor` with `Proxied`.

More results from the tests:

- `Smith, John A.` → `Person`: `Surname` "Smith", `GivenName` "John", `MiddleInitial` "A."
- `Mr. and Mrs. John Smith` → `Household`: `PrefixMarital` "Mr.", `And` "and", `SecondPrefixMarital` "Mrs.", `GivenName` "John", `Surname` "Smith"
- `Acme Widgets, Inc.` → `Corporation`: `CorporationName` "Acme Widgets", `CorporationLegalType` "Inc."
- `Smith & Sons LLC` → `Corporation`: `CorporationName` "Smith", `CorporationNameAndCompany` "& Sons", `CorporationLegalType` "LLC"

### Choosing the model

The generic model decides between people and companies itself, and sometimes reads a person's name as a company: `José María García-López` gives one `CorporationName`. When you know what the column holds, set `type`: with `"person"` the same string gives `GivenName` "José", `MiddleName` "María", `Surname` "García-López". The reverse also holds: `Next Level LLC` with `"person"` gives `GivenName` "Next", `Surname` "Level", `SuffixOther` "LLC", and with `"company"` gives `CorporationName` "Next Level", `CorporationLegalType` "LLC".

### When the parts can't be joined

If the same label shows up in two separate places, probablepeople raises `RepeatedLabelError`. This module reports it instead of guessing, with every word and its label so you can route the record to a person:

```json
{
  "name": "John Smith John Smith",
  "parsed_name": {
    "parsed": false, "type": null, "parts": null,
    "error": "the label GivenName appears in two separate places, so the parts can't be joined; check the tokens",
    "repeated_label": "GivenName",
    "tokens": [ { "token": "John", "label": "GivenName" }, { "token": "Smith", "label": "Surname" }, "..." ]
  }
}
```

(That is with `"type": "person"`; the generic model reads this string as one `CorporationName`.) The labels in `tokens` are those of the model that was used. An empty or missing name, or one with only characters that are not part of a word (such as `,` or `()`), gives `"parsed": false` with `"error": "no name"`.

### Several fields

With a list of fields, `into` holds one result per field:

```json
{ "buyer": "Ms. Ana Lima", "seller": { "contact": "Smith & Sons LLC" },
  "_options": { "fields": ["buyer", "seller.contact"], "into": "names" } }
```

gives `"names": { "buyer": { "parsed": true, "type": "Person", "parts": { "PrefixMarital": "Ms.", "GivenName": "Ana", "Surname": "Lima" } }, "seller.contact": { "parsed": true, "type": "Corporation", "parts": { ... } } }`. A record with none of the fields gives `"ok": false` and an error.

### Many records in one call

With `list`, every item of that list is parsed (objects use `field` or `fields`; plain strings are parsed as they are), and a summary is added:

```json
{ "rows": [ { "id": 1, "name": "Mr. and Mrs. John Smith" }, "Johnson & Johnson", { "id": 3 } ], "_options": { "list": "rows" } }
```

adds `parsed_name` to each item (a plain string becomes `{ "name": ..., "parsed_name": ... }`) and `"name_parser_summary": { "parsed": 2, "repeated_label": 0, "no_name": 1 }`.

## Use it in a Neblex flow

1. Download `name-parser.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `name-parser`.
3. Add a step that uses the module's **Run module** operation with the name field. Route on `parsed_name.parsed` and `parsed_name.type`: map `GivenName` and `Surname` into your contact fields, send corporations to the account path, and send `parsed: false` records to a person with a Form step.

## Limits

- Results match Python probablepeople 0.5.6: the tests compare 6,636 names (probablepeople's labeled person and company training data and its test data, its "tricky" Chicago employee names, 1,000 names from its Georgia campaign finance list, and our own messy names: titles, suffixes, nicknames, "Last, First", couples, companies with legal types, all caps, extra spaces, initials, names in other scripts, and edge cases) with each of the three models: the same tokens, the same label for every word, the same parts and type, the same repeated-label cases, the exact model attributes of the words of 264 names, and the same Double Metaphone codes for 9,669 words.
- The labels come from statistical models trained mostly on US names. They are usually right on ordinary names and can be wrong on unusual ones, exactly as probablepeople is; check `parsed` and `type`, and set `type` when you know whether the column holds people or companies.
- Word characters, letters and digits follow Python 3.12's Unicode rules, from tables generated by `tools/gen_tables.py`. Upper and lower case use Rust's Unicode tables, which may differ from Python 3.12 for characters added to Unicode after version 15.0.

## Build and test

```sh
../build.sh name-parser
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/reference.py` regenerates `test/reference.json` from Python probablepeople, using the inputs in `test/inputs/` (from the probablepeople repository, MIT). `test/wasm_parity.py` runs a built `name-parser.wasm` over every case with wasmtime and compares it with the reference. `tools/gen_tables.py` regenerates `src/unicode_tables.rs` and `model/names.bin` (probablepeople's name tables, front-coded). `test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.

The models in `model/` are probablepeople's trained models, copied unchanged from the probablepeople 0.5.6 package (SHA-256 `277a1e0c6dfa44e04ad6b8b19694c73b7ad3b31da787a2bc44d06aa67e55141c` generic, `63c655fc4167f574f53361b6c0dd3d917e4aab32d26cbe7f09ce3b32fa3ca18d` person, `90f5aa0bf3a42c580fcfc431cb7bd373dc7beeec74f07c953f2b64aa7bb9e836` company). probablepeople is Copyright 2014 The Atlanta Journal Constitution, MIT License ([model/LICENSE-probablepeople](model/LICENSE-probablepeople)). `src/metaphone.rs` is a port of the C++ Double Metaphone code in the DoubleMetaphone 1.2 package (Maurice Aubrey's implementation of Lawrence Philips' algorithm), Artistic License 2.0 ([model/LICENSE-doublemetaphone](model/LICENSE-doublemetaphone)).
