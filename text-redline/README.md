# text-redline

Compares an original text with an edited version and shows what changed, like tracked changes in a word processor. It returns each change with a little context, an HTML redline with deleted words struck through and inserted words underlined, the same redline as plain text, and a unified diff.

Use it when an AI model or an agent rewrites something a person must approve, such as a contract clause, a knowledge-base article, a product description or a reply: the approver reads only what changed instead of comparing two versions. It also works for any two versions of a text, such as a policy before and after an update. Neblex's Compare step compares records field by field; this module compares the words inside a text.

## Input

```json
{
  "contract_id": "MSA-2026-114",
  "clause": "8.2 Payment terms",
  "original": "Customer shall pay each invoice within 30 days of the invoice date. Late payments accrue interest at 1% per month. Either party may terminate this Agreement with 60 days' written notice.",
  "revised": "Customer shall pay each invoice within 45 days of the invoice date. Late payments accrue interest at 1.5% per month. Either party may terminate this Agreement with 30 days' written notice, and Supplier may suspend service for non-payment."
}
```

| `_options` key | Meaning | Default |
|---|---|---|
| `original_field`, `revised_field` | The fields to compare (dotted paths work) | `original`, `revised` |
| `by` | `word`, `sentence`, `line` or `char`: the smallest piece that is marked as changed | `word` |
| `whitespace` | `normalize`: runs of spaces count as one space and a changed line or paragraph break counts as a change; `ignore`: whitespace never counts; `exact`: every space counts | `normalize` |
| `ignore_case` | Treat `ACME` and `Acme` as the same | `false` |
| `context_chars` | Characters of context before and after each change | `40` |
| `context_lines` | Lines of context in the unified diff | `3` |
| `max_tokens` | Stop with an error for texts longer than this many words (or sentences, lines, characters) | `200000` |

## Output

For `test/sample.json`, the record comes back with `redline` added (`html` shortened):

```json
{
  "redline": {
    "changed": true,
    "similarity": 0.8116,
    "stats": { "unit": "words", "original": 31, "revised": 38, "deleted": 3, "inserted": 10, "changes": 4, "replacements": 3, "insertions": 1, "deletions": 0 },
    "changes": [
      { "type": "replace", "original": "30", "revised": "45", "original_start": 39, "original_end": 41, "revised_start": 39, "revised_end": 41, "context_before": "Customer shall pay each invoice within", "context_after": "days of the invoice date. Late" },
      { "type": "replace", "original": "1", "revised": "1.5", "original_start": 101, "original_end": 102, "revised_start": 101, "revised_end": 104, "context_before": "Late payments accrue interest at", "context_after": "% per month. Either party may" },
      { "type": "replace", "original": "60", "revised": "30", "original_start": 162, "original_end": 164, "revised_start": 164, "revised_end": 166, "context_before": "may terminate this Agreement with", "context_after": "days' written notice." },
      { "type": "insert", "original": "", "revised": ", and Supplier may suspend service for non-payment", "original_start": 185, "original_end": 185, "revised_start": 187, "revised_end": 237, "context_before": "Agreement with 60 days' written notice", "context_after": "." }
    ],
    "html": "Customer shall pay each invoice within <del style=\"...\">30</del><ins style=\"...\">45</ins> days of the invoice date. ...",
    "marked_text": "Customer shall pay each invoice within [-30-]{+45+} days of the invoice date. Late payments accrue interest at [-1-]{+1.5+}% per month. Either party may terminate this Agreement with [-60-]{+30+} days' written notice{+, and Supplier may suspend service for non-payment+}.",
    "unified": "--- original\n+++ revised\n@@ -1 +1 @@\n-Customer shall pay each invoice within 30 days ...\n+Customer shall pay each invoice within 45 days ...\n",
    "warnings": []
  },
  "ok": true
}
```

- `changes`: each change with its text before and after, character positions in both texts and context from the original. Neighbouring changed words are one change ("quick brown" to "slow red"), and numbers and words with apostrophes or hyphens stay whole (`1,234.50`, `don't`).
- `html`: the revised text with deletions in red and struck through and insertions in green and underlined (inline styles, so it shows in e-mail), line breaks as `<br>`.
- `marked_text`: the same as plain text, with `[-deleted-]` and `{+inserted+}`, for places that don't show HTML.
- `unified`: a line-by-line diff in the format of `git diff`, empty when nothing changed.
- `similarity`: the share of words left unchanged, from 0 to 1. `stats` counts words (or sentences, lines or characters, with `by`).

## Use it in a Neblex flow

1. Download `text-redline.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `text-redline`.
3. After the AI step that rewrites the text, add a step that uses the module's **Run module** operation with the old text in `original` and the new one in `revised`. Branch on `redline.changed`, send the `html` or `marked_text` to the approver, and use `similarity` to decide how much review a change needs.

## Limits

- The comparison takes longer the more two texts differ. When a word-by-word comparison of a long, heavily rewritten text would take too long, the module compares it by sentence, then by line, and as a last resort shows it as one replacement, and says so in `warnings`. Texts with a few edits are always compared word by word: in our test, 159 comparisons of real document versions took at most 15 ms each.
- Moved text shows as a deletion in one place and an insertion in another.
- Formatting isn't compared: give it plain text or Markdown, not HTML.

## Build and test

```sh
../build.sh text-redline
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
