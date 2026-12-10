# text-fixer

Repairs broken text: mojibake (UTF-8 text that was read as Windows-1252, Latin-1, MacRoman, Windows-1251 and other single-byte encodings, so `Café` shows up as `CafÃ©` and `don’t` as `donâ€™t`), text garbled twice, or garbled only in places, HTML entities left in plain text, curly quotes, ligatures, full-width characters, terminal color codes, stray control characters and mixed line breaks. Use it on data that passed through a CSV export, an old database, an email gateway or a spreadsheet before it reaches the next system.

It gives the same results as the Python [ftfy](https://github.com/rspeer/python-ftfy) library (6.3.1) with its default settings, including the list of steps ftfy reports for each fix. It is a Rust port of ftfy's `fix_text` and `fix_and_explain`: the same heuristic for deciding when text looks garbled, the same order of encodings to try, and the same fixers. Its character tables are generated from ftfy and Python 3.12 (Unicode 15.0) by `tools/gen_tables.py`. ftfy is Copyright 2023 Robyn Speer and licensed under the Apache License 2.0 ([LICENSE-ftfy](LICENSE-ftfy)); this port follows its code closely.

Text that is already correct is left alone. ftfy is careful, but it is a heuristic: a few unusual strings that look like mojibake are changed (a line that starts with `Â ` becomes a non-breaking space, as in ftfy). The steps in the output show what was done.

## Input

One record or an array of records. By default the module fixes the `text` field; name others with `fields`:

```json
{ "id": "C-1042", "company": "MÃ¼ller GmbH", "note": "Ã¢â‚¬Å“Rush orderÃ¢â‚¬Â\u009d â€” call Ren&eacute;e",
  "_options": { "fields": ["company", "note"] } }
```

| `_options` key | Meaning | Default |
|---|---|---|
| `fields` (or `field`) | The field or fields to fix (dotted paths such as `contact.name` work), or `"*"` for every text value in the record, nested ones included | `"text"` |
| `into` | Where to write the report of what changed | `"text_fixes"` |
| `explain` | Include ftfy's steps for each fix | `true` |
| `list` | Fix every item of this list field in one call (see below) | none |
| `unescape_html` | `"auto"` (decode entities unless the text contains `<`, so HTML stays HTML), `true` or `false` | `"auto"` |
| `fix_encoding` | Repair mojibake | `true` |
| `fix_latin_ligatures` | `ﬁ` → `fi` | `true` |
| `fix_character_width` | Full-width `ＡＢＣ１２３` → `ABC123`, half-width katakana → full-width | `true` |
| `uncurl_quotes` | `“ ” ‘ ’` → `" '` | `true` |
| `fix_line_breaks` | `\r\n`, `\r`, U+2028, U+2029 and U+0085 → `\n` | `true` |
| `remove_terminal_escapes` | Remove ANSI color and cursor codes | `true` |
| `remove_control_chars` | Remove control characters that don't belong in text (keeps tab and line breaks) | `true` |
| `normalization` | `"NFC"` or `null` for none | `"NFC"` |

## Output

The fields are fixed in place, and the report says what changed:

```json
{
  "id": "C-1042",
  "company": "Müller GmbH",
  "note": "\"Rush order\" — call Renée",
  "text_fixes": {
    "changed": 2,
    "fixes": [
      { "field": "company", "from": "MÃ¼ller GmbH", "to": "Müller GmbH",
        "steps": [["encode", "latin-1"], ["decode", "utf-8"]] },
      { "field": "note", "from": "Ã¢â‚¬Å“Rush orderÃ¢â‚¬Â\u009d â€” call Ren&eacute;e", "to": "\"Rush order\" — call Renée",
        "steps": [["apply", "unescape_html"], ["apply", "decode_inconsistent_utf8"], ["apply", "uncurl_quotes"]] }
    ]
  }
}
```

- `changed` is the number of fields that changed; `fixes` is empty when the text was already fine.
- Steps are ftfy's: `["encode", <encoding>]` then `["decode", "utf-8"]` undoes one layer of mojibake (the encodings are `latin-1`, `sloppy-windows-1252`, `sloppy-windows-1251`, `sloppy-windows-1250`, `sloppy-windows-1253`, `sloppy-windows-1254`, `sloppy-windows-1257`, `iso-8859-2`, `macroman` and `cp437`); `["transcode", ...]` repairs bytes lost along the way; `["apply", <fixer>]` names one of the fixers above or `decode_inconsistent_utf8` (garbled only in places); `["normalize", "NFC"]`. Text is fixed line by line, so a multi-line value lists the steps of every line.
- A record without any of the named fields gives `"ok": false` and an error.

### Lists

With `list`, every item of a list field is fixed in one call. Text items become `{ "text", "changed" }` (plus `from` and `steps` when changed and `explain` is on); object items are fixed like records and get their own report:

```json
{ "names": ["SÃ£o Paulo", "Zürich"], "_options": { "list": "names", "explain": false } }
```

```json
{
  "names": [ { "text": "São Paulo", "changed": true }, { "text": "Zürich", "changed": false } ],
  "text_fixer_summary": { "items_changed": 1, "fields_changed": 1 }
}
```

## Tests

`test/reference.py` records what Python ftfy 6.3.1 returns (Python 3.12) for 6,618 cases in `test/reference.json`: ftfy's own test cases, multilingual sentences garbled through every encoding above (one and two layers), sentences with garbled fragments, text with each of the other problems, random strings built from the characters mojibake is made of, and the option combinations above. `cargo test` checks that this module gives the same fixed text, the same steps and the same `fix_encoding` result for every case. It does.

## Limits

- Text values only; numbers, booleans and nulls are left as they are.
- ftfy's `fix_surrogates` has nothing to do here (JSON text can't carry lone surrogates), and ftfy's lower-level switches (`restore_byte_a0`, `replace_lossy_sequences`, `decode_inconsistent_utf8`, `fix_c1_controls`) always use their defaults.
- Text is fixed in segments of at most 1,000,000 characters, as in ftfy.
