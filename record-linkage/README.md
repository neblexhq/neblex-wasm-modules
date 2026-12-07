# record-linkage

Finds records that describe the same person, company or product, within one list (deduplication) or across two lists (linkage), and says how sure it is. It uses the Fellegi-Sunter model, the probabilistic method behind tools such as Splink. Each field is compared at several levels (exact, close, similar, different), and each level adds or takes away evidence, so an exact date of birth counts for much more than an exact city. How much each level counts is learned from your data. Every pair gets a probability, a class (`match`, `review` or `non_match`) and a breakdown by field, and matching records are grouped into clusters.

Neblex's built-in **Deduplicate** step finds duplicates by exact, Jaro-Winkler, edit distance or Soundex rules and applies survivorship. Use this module when one rule doesn't fit every field, when you want a probability and an explanation for each pair, or to link two lists.

## Input

All the records in one call: a `records` list to deduplicate, or `left` and `right` lists to link (for example after an Aggregate step):

```json
{
  "records": [
    { "id": "C-101", "name": "Dana Reyes", "company": "Acme Widgets LLC", "email": "dana.reyes@acme.example", "zip": "94107" },
    { "id": "C-102", "name": "Dana Reyes", "company": "ACME Widgets", "email": "dreyes@acme.example", "zip": "94107" }
  ],
  "_options": {
    "fields": [
      { "field": "name", "method": "jaro_winkler" },
      { "field": "company", "method": "soft_tfidf", "ignore_words": ["legal_suffixes"] },
      { "field": "email", "method": "exact" },
      { "field": "zip", "method": "exact" }
    ],
    "blocking": [["zip"], ["name:soundex"], ["email"]]
  }
}
```

| `_options` key | Meaning | Default |
|---|---|---|
| `fields` | How to compare: a list of field names (compared with Jaro-Winkler) or objects, see below | required |
| `blocking` | Which pairs to compare: a list of rules, each a list of keys that must be equal. A pair is compared when any rule puts both records together. Keys are a field (dotted paths work) with an optional transform: `soundex`, `first3` (any number), `last4`, `first_word`, `last_word`, `digits`, `year`, `domain` (of an email) | compare all pairs |
| `estimate` | Learn `m` from the data with expectation maximisation (EM) | `true` |
| `prior` | The chance that two records picked at random match; estimated when not set | estimated |
| `match_threshold`, `review_threshold` | Probabilities from which a pair is a `match` or goes to `review` | `0.95`, `0.5` |
| `return_all_pairs` | Also return `non_match` pairs | `false` |
| `max_pairs` | Stop with an error, rather than run for a long time, when more pairs than this would be compared | `2000000` |
| `max_returned` | Most pairs returned, highest probability first | `5000` |
| `id_field` | The field that identifies a record | `id`, else the position in the list |
| `token_threshold` | How close two words must be (Jaro-Winkler) to count as the same word in Soft TF-IDF | `0.9` |

Each entry in `fields`:

| Key | Meaning |
|---|---|
| `field` | The field (dotted paths work) |
| `name` | A name for it in the output, when the same field is compared twice |
| `method` | `exact`; `jaro_winkler` (names); `edit` (Levenshtein, codes and ids); `soft_tfidf` (company names, product titles, addresses: rare words weigh more, and words with typos still count); `soundex` (exact, sounds alike, different); `numeric` (amounts) |
| `thresholds` | Similarity cut-offs for the levels between exact and different: `jaro_winkler` `[0.92, 0.8]`, `edit` `[0.85, 0.7]`, `soft_tfidf` `[0.8, 0.5]`; for `numeric`, relative differences `[0.01, 0.1]` (within 1%, within 10%) |
| `ignore_words` | Words left out before comparing, such as `["legal_suffixes"]` (Inc, Corp, LLC, Ltd, GmbH, AG, SA, BV...) or your own |
| `m`, `u` | Fixed probabilities per level, from `different` to `exact`: how often a level occurs among true matches (`m`) and among non-matches (`u`). Leave them out to learn them |

Text is compared without case, accents or punctuation. A missing value counts as neither for nor against a match.

## Output

For `test/sample.json`, six CRM contacts:

```json
{
  "source": "crm-contacts",
  "pairs": [
    {
      "a": "C-101", "b": "C-102", "probability": 0.9996, "match_weight": 11.42, "class": "match",
      "fields": {
        "name": { "level": "exact", "similarity": 1.0, "weight": 6.91, "values": ["Dana Reyes", "Dana Reyes"] },
        "company": { "level": "exact", "similarity": 1.0, "weight": 5.91, "values": ["Acme Widgets LLC", "ACME Widgets"] },
        "email": { "level": "different", "similarity": 0.0, "weight": -1.32, "values": ["dana.reyes@acme.example", "dreyes@acme.example"] },
        "zip": { "level": "exact", "similarity": 1.0, "weight": 4.17, "values": ["94107", "94107"] }
      }
    }
  ],
  "clusters": [
    { "cluster": 1, "ids": ["C-101", "C-102"], "size": 2 },
    { "cluster": 2, "ids": ["C-103", "C-104"], "size": 2 }
  ],
  "stats": { "records": 6, "possible_pairs": 15, "compared_pairs": 15, "matches": 2, "reviews": 0, "converged": true },
  "parameters": { "match_rate": 0.05, "fields": [ { "name": "email", "levels": ["different", "exact"], "m": [0.4, 0.6], "u": [0.999, 0.001], "weights": [-1.32, 9.23] } ] },
  "warnings": [],
  "ok": true
}
```

`weight` is log2(m / u) for the level found: positive weights are evidence for a match, negative against. `match_weight` adds them to the prior, and `probability` follows from it. `parameters` shows what was learned for every field, so you can check it and reuse it as fixed `m` and `u` for later runs. In link mode, `a` is from `left` and `b` from `right`, and clusters list `left_ids` and `right_ids`.

## How the weights are learned

- `u` comes from up to 20,000 random pairs, nearly all of them non-matches.
- `m` and the match rate come from expectation maximisation over the compared pairs. Pairs found by a blocking rule always agree on that rule's fields, so, as in Splink, each rule is estimated on its own with those fields left out, and the results are averaged. A field that is in every blocking rule can't be estimated; set its `m`, or add a rule without it.
- The match rate is then estimated over all possible pairs, counting pairs that were never compared as non-matches.

On a test list of 11,000 people with 1,000 duplicates (typos in names, missing emails, changed cities), blocked on date of birth, Soundex of the last name with the first two letters of the first name, and email, the module compared 48,780 of 60 million possible pairs in 0.24 seconds. It found 99.9% of the duplicates, and 99.8% of the pairs it called matches were true duplicates. No `m` or `u` values were set by hand.

## Use it in a Neblex flow

1. Download `record-linkage.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `record-linkage`.
3. Gather the records into one list (an Aggregate step, or a Data Table query), add a step that uses the module's **Run module** operation with the list in `records`, then unwind `pairs` or `clusters`: merge `match` pairs, and send `review` pairs to a person with a Form step.

## Limits

- All records come in one call, so the list must fit in the module's memory: 11,000 records used about 26 MB.
- Without blocking, every pair is compared; up to a few thousand records that is fine. Above that, add blocking rules (`max_pairs` stops a run that would be too big).
- Estimation works best with at least a few hundred compared pairs and some duplicates among them. For small lists, set `m` and `u`, as `test/sample.json` does.
- Soft TF-IDF learns how rare each word is from the values in the call, so it works best on lists of at least a few dozen records.

## Build and test

```sh
../build.sh record-linkage
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
