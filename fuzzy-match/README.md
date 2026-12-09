# fuzzy-match

Finds the closest matches for a value in a list of choices, such as a supplier name on an invoice against your vendor master, a free-text product name against your catalog, or a company name from an email against your CRM accounts. It uses the same scorers as the RapidFuzz library (`ratio`, `partial_ratio`, `token_sort_ratio`, `token_set_ratio`, `WRatio` and the others) and gives the same scores from 0 to 100, so a threshold tuned in a Python script (`score >= 85`) gives the same result here. It can also score two values against each other.

Neblex's built-in **Lookup** step joins on an exact key, and the **Deduplicate** step finds duplicates within one set of records. Use this module when the value you have is spelled differently from the one in your reference list. To find duplicates with probabilities and a per-field explanation, use [record-linkage](../record-linkage).

## Input

One record, its choices and the options (`test/sample.json`):

```json
{
  "invoice_id": "INV-20931",
  "supplier_name": "ACME Corp.",
  "vendors": [
    { "vendor_id": "V-100", "name": "Acme Corporation" },
    { "vendor_id": "V-200", "name": "Apex Manufacturing" },
    { "vendor_id": "V-300", "name": "Acme Tools Ltd" },
    { "vendor_id": "V-400", "name": "Initech LLC" },
    { "vendor_id": "V-500", "name": "Umbrella Health" }
  ],
  "_options": { "query_field": "supplier_name", "choices_field": "vendors", "choice_key": "name", "score_cutoff": 85, "limit": 3 }
}
```

The choices can be a list of text values, a list of records (name the field to match in `choice_key`), or an object of key to text value, like a Python dict (`{ "V-100": "Acme Corporation" }`), in which case each match returns its `key`.

| `_options` key | Meaning | Default |
|---|---|---|
| `mode` | `extract`: match a value against the choices; `score`: compare two values | `extract` when the choices field exists, otherwise `score` |
| `query_field` | The value to look up (dotted paths work) | `query` |
| `choices_field` | The list (or object) of choices | `choices` |
| `choice_key` | For choices that are records: the field to match | none |
| `scorer` | One of the scorers below. Python names work too (`fuzz.token_sort_ratio`, `JaroWinkler`, `Levenshtein.normalized_similarity`). In `score` mode, `all` returns every scorer | `WRatio` |
| `processor` | `default`: lowercase, punctuation to spaces, trimmed (RapidFuzz's `utils.default_process`); `none`: compare the text as it is | `default` |
| `score_cutoff` | Leave out choices that score below this | `0` |
| `limit` | Most matches to return, best first; `0` returns all | `5` |
| `list` | A field holding many records (or text values) to match against the same choices in one call | none |
| `into` | Where to put the result | `fuzzy_match` (`fuzzy_score` in score mode) |
| `include_choice_record` | Return the whole choice record with each match | `true` |
| `a_field`, `b_field` | The two values to compare in score mode | `a`, `b` |

RapidFuzz 3 doesn't process text unless you pass `processor=utils.default_process`. When you move a script that calls the scorers without a processor, set `"processor": "none"` to get the same scores.

### Scorers

| Scorer | Good for |
|---|---|
| `WRatio` | A good default for names: picks the best of the scorers below by how different the lengths are |
| `ratio`, `QRatio` | Whole-string similarity (Indel distance) |
| `partial_ratio` | One value inside another: "Acme" in "Acme Corporation Ltd" |
| `token_sort_ratio` | The same words in another order: "Smith, John" and "John Smith" |
| `token_set_ratio`, `token_ratio` | One value has extra words: "Acme" and "Acme Holdings Group" |
| `partial_token_sort_ratio`, `partial_token_set_ratio`, `partial_token_ratio` | The partial and token ideas combined |
| `levenshtein` | Codes and ids, where every character counts |
| `jaro`, `jaro_winkler` | Short names and typos (Jaro-Winkler weighs the first letters more) |

## Output

For `test/sample.json`, the record comes back with `fuzzy_match` added (the choice list isn't returned, so a large list doesn't make the record large):

```json
{
  "invoice_id": "INV-20931",
  "supplier_name": "ACME Corp.",
  "fuzzy_match": {
    "query": "ACME Corp.",
    "scorer": "WRatio",
    "matched": true,
    "best": { "choice": "Acme Corporation", "score": 90.0, "index": 0, "record": { "vendor_id": "V-100", "name": "Acme Corporation" } },
    "margin": 4.5,
    "matches": [
      { "choice": "Acme Corporation", "score": 90.0, "index": 0, "record": { "vendor_id": "V-100", "name": "Acme Corporation" } },
      { "choice": "Acme Tools Ltd", "score": 85.5, "index": 2, "record": { "vendor_id": "V-300", "name": "Acme Tools Ltd" } }
    ]
  }
}
```

`margin` is how far the best match is ahead of the next choice that also reached `score_cutoff` (`null` when no other choice did). Here Acme Tools Ltd also passed, only 4.5 points behind, so the flow should send this invoice to a person rather than book it to V-100 automatically.

### Many records in one call

Put the records in a list field and name it in `list`, for example after an Aggregate step. The choices are read once for the whole list:

```json
{
  "invoices": [
    { "id": 1, "supplier": "Initech, L.L.C." },
    { "id": 2, "supplier": "Umbrela Health" },
    { "id": 3, "supplier": "Globex" }
  ],
  "vendors": { "V-400": "Initech LLC", "V-500": "Umbrella Health", "V-100": "Acme Corporation" },
  "_options": { "list": "invoices", "query_field": "supplier", "choices_field": "vendors", "score_cutoff": 85, "limit": 1 }
}
```

Each record gets its own `fuzzy_match`, and a summary is added:

```json
{
  "invoices": [
    { "id": 1, "supplier": "Initech, L.L.C.", "fuzzy_match": { "matched": true, "best": { "choice": "Initech LLC", "key": "V-400", "score": 88.0 }, "...": "..." } },
    { "id": 2, "supplier": "Umbrela Health", "fuzzy_match": { "matched": true, "best": { "choice": "Umbrella Health", "key": "V-500", "score": 96.55172413793103 }, "...": "..." } },
    { "id": 3, "supplier": "Globex", "fuzzy_match": { "matched": false, "best": null, "matches": [], "...": "..." } }
  ],
  "fuzzy_summary": { "queries": 3, "matched": 2, "unmatched": 1, "choices": 3 }
}
```

### Score two values

```json
{ "a": "Smith, John", "b": "John Smith Jr.", "_options": { "scorer": "all" } }
```

adds every score, which helps you pick a scorer and a threshold:

```json
{ "fuzzy_score": { "WRatio": 95.0, "ratio": 58.33333333333333, "token_sort_ratio": 86.95652173913044, "token_set_ratio": 100.0, "partial_ratio": 73.6842105263158, "jaro_winkler": 68.86816886816888, "levenshtein": 30.76923076923077, "...": "..." } }
```

With one scorer the result is `{ "scorer": "token_sort_ratio", "score": 86.95652173913044 }`, plus `matched` when you set `score_cutoff`. With `list`, every record in the list is scored on its own `a` and `b`.

## Use it in a Neblex flow

1. Download `fuzzy-match.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `fuzzy-match`.
3. Read your reference list (a Data Table query or a connector step), then add a step that uses the module's **Run module** operation with the value to match and the list as the choices. Route on `fuzzy_match.matched` and `fuzzy_match.margin`: use the best match's record when it's clearly ahead, send close calls to a person with a Form step, and send records with no match to be created or reviewed.

## Limits

- Scores match Python RapidFuzz 3.14: the tests compare 6,448 scores (496 pairs of strings, every scorer), the text processing and 105 extract calls with it. Python's `process.extract` has the same ordering: best first, ties in choice order.
- Speed depends on the scorer: in our test, `WRatio` took about 2.3 µs per comparison (200 names against 5,000 choices in 2.3 s), and `token_sort_ratio` with a `score_cutoff` about 0.07 µs, because choices whose length can't reach the cutoff are skipped. For very large lists, narrow the choices first (by country, first letter or category) or use a cheaper scorer.
- The whole choice list comes in each call and must fit in the module's memory.
- Text is compared character by character. Abbreviations ("Intl" and "International") and legal suffixes ("Inc", "GmbH") are not expanded; strip or normalize them first if they matter.

## Build and test

```sh
../build.sh fuzzy-match
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/reference.py` regenerates `test/reference.json`, the RapidFuzz scores the tests compare against. `test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
