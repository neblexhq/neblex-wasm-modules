# grounding-checker

Checks an AI answer against the texts it should be based on, such as knowledge-base articles, an order record or retrieved passages. It finds the facts in the answer that can be checked (quotes, amounts, percentages, numbers, dates, order and ticket ids, phone numbers, links, e-mail addresses and names) and looks for each one in the sources. Each fact is reported as supported, altered or unsupported, with the passage it came from, and the answer gets a verdict: `pass`, `review` or `fail`.

Use it after an AI step or an agent writes a reply, a summary or a report, and before the text goes to a customer or into a system: send `pass` on, and route `review` and `fail` to a person with the unsupported facts listed. It needs no second model call. It checks facts, not meaning: a sentence with no checkable fact in it is not judged.

## Input

The answer and its sources: a string, a list of strings, or a list of objects with `text` and `id`:

```json
{
  "ticket_id": "T-20931",
  "answer": "Hi Dana, your refund for order SO-4411 ($740.00) was approved on December 2, 2026 and goes back to your original card within 5 business days. As our policy says, \"orders over $500 need approval from a team lead\", so Omar Haddad signed it off. You can follow it at https://help.acme.example/refunds.",
  "sources": [
    { "id": "kb-refund-policy", "text": "Refund policy (updated March 3, 2026). Refunds are issued to the original payment method within 10 business days. Orders over $500 need approval from a team lead. Track refunds at https://help.acme.example/refunds." },
    { "id": "order-SO-4411", "text": "Order SO-4411, customer Dana Reyes. Refund of $740.00 requested Nov 30, 2026; approved by Omar Haddad on Dec 2, 2026." }
  ]
}
```

| `_options` key | Meaning | Default |
|---|---|---|
| `answer_field`, `sources_field` | Where the answer and the sources are (dotted paths work) | `answer`, `sources` |
| `source_text_field`, `source_id_field` | In source objects, the text and the id. `content`, `chunk`, `body` and `passage` are also read as text, and `source`, `title` and `url` as the id | `text`, `id` |
| `checks` | Which facts to check: `quotes`, `amounts` (money and percentages), `numbers`, `dates`, `ids`, `phones`, `links`, `emails`, `names` | all |
| `ignore` | Words and names never reported, such as your company or product name | none |
| `min_quote_words` | Shortest quotation checked, in words | `4` |
| `quote_threshold` | How close, from 0 to 1, a quotation must be to a source passage to count as `altered` rather than `unsupported` | `0.8` |
| `derived` | Accept an amount that is the sum or difference of two amounts in the same source, in the same currency | `true` |

## Output

For `test/sample.json` (excerpts shortened):

```json
{
  "ticket_id": "T-20931",
  "claims": [
    { "type": "name", "text": "Dana", "status": "supported", "source": "order-SO-4411", "excerpt": "Order SO-4411, customer Dana Reyes. Refund of $740.00 requested Nov 30, 2026; approved...", "start": 3, "end": 7 },
    { "type": "id", "text": "SO-4411", "status": "supported", "source": "order-SO-4411", "start": 31, "end": 38 },
    { "type": "amount", "text": "$740.00", "status": "supported", "source": "order-SO-4411", "start": 40, "end": 47 },
    { "type": "date", "text": "December 2, 2026", "status": "supported", "source": "order-SO-4411", "start": 65, "end": 81 },
    {
      "type": "number", "text": "5", "status": "unsupported", "start": 125, "end": 126,
      "source": "kb-refund-policy", "note": "the sources say \"10 business days\"",
      "excerpt": "...Refunds are issued to the original payment method within 10 business days. Orders over $500 need approval from a team..."
    },
    { "type": "quote", "text": "orders over $500 need approval from a team lead", "status": "supported", "similarity": 1.0, "source": "kb-refund-policy", "start": 163, "end": 210 },
    { "type": "name", "text": "Omar Haddad", "status": "supported", "source": "order-SO-4411", "start": 216, "end": 227 },
    { "type": "link", "text": "https://help.acme.example/refunds", "status": "supported", "source": "kb-refund-policy", "start": 264, "end": 297 }
  ],
  "claim_count": 8,
  "supported": 7,
  "altered": 0,
  "unsupported": 1,
  "score": 0.875,
  "verdict": "fail",
  "ok": true
}
```

`start` and `end` are character positions in the answer. For an unsupported number, the `note` and `excerpt` show a number in the sources followed by the same word, when there is one. `score` is the share of facts that are supported. `verdict` is:

- `fail`: a quotation, amount, percentage, number, date, id, phone number, link or e-mail address is not in the sources, or a quotation is worded differently
- `review`: a name is not in the sources or is spelled differently
- `pass`: every fact found is supported, or there was nothing to check

## How facts are matched

| Type | Supported when the sources have |
|---|---|
| `quote` (4 words or more, in straight, curly or « » quotation marks) | The same words in the same order, ignoring case and punctuation. Close wording is `altered`, with the source passage and a similarity |
| `amount`, `percent`, `number` | The same value, whatever the format: `$1,234.50`, `1.234,50 €`, `EUR 480,000`, `twelve`, `1.2 million`, `3.4k`. A different currency is not a match. Rounding counts only when the answer says so ("about", "around", "nearly", "over", "~") or uses a scale word ("1.2 million"), and only to the precision written. Percentages match fractions (`99.9%` and `0.999`), and times and data sizes convert (`0.16 s` and `157 ms`, `26 MB` and `26,000 KB`). Sums and differences of two amounts are `derived` |
| `date` | The same day in any common format: `2026-12-02`, `12/02/2026` (read both ways), `December 2, 2026`, `2 Dec 2026`. A date without a year in the sources supports one with a year, unless the sources have the same day in another year |
| `id` | The same order number, ticket id or SKU (`SO-4411`, `INV-2026-0042`, `#88213`) |
| `phone` | The same digits, or the end of a longer number (`555-0142` in `+1 907 555 0142`) |
| `link`, `email` | The same address. A link to an unknown page on a site the sources mention is noted |
| `name` | The same capitalized words, in any order within a few words (`Dana Reyes` and `Reyes, Dana`). Close spelling (`Hadad` for `Haddad`) is `altered`. A capitalized word that only starts a sentence is not taken as a name |

## Use it in a Neblex flow

1. Download `grounding-checker.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `grounding-checker`.
3. After the AI step or agent, add a step that uses the module's **Run module** operation with the reply in `answer` and the texts the model was given (the retrieved passages or the records it looked up) in `sources`. Branch on `verdict`: send `pass` on, and send `review` and `fail` to a person in a Form step, showing the `claims` that are not supported.

## Limits

- It checks the facts it can find, not what the answer means. "Refunds are never issued" next to a source that says they are passes if it contains no checkable fact. Pair it with a person or an AI review for tone and meaning.
- Facts the model worked out are not in the sources: a percentage computed from two counts, a date "two weeks from now", a total of more than two amounts. They are reported as unsupported, for a person to check.
- Abbreviations and other names for the same thing aren't matched: `NS` for `Nova Scotia`, `the client` for a company name.
- Number words are read up to ninety. Times of day, version numbers and IP addresses aren't checked.

In our test, 418 sentences taken from 150 real documents and checked against their own document gave no false flags, and planted errors in the same sentences were caught: 89 of 91 changed numbers, 37 of 38 changed dates and every changed name. A 22,000-character answer checked against ten sources of 37,000 characters each took about half a second.

## Build and test

```sh
../build.sh grounding-checker
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
