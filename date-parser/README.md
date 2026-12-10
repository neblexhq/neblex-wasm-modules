# date-parser

Reads dates and times written in almost any format and returns them as ISO 8601: `March 5th, 2024 5pm`, `05/03/24`, `Thu, 07 Mar 2024 09:14:02 -0500`, `20240305T1730`, `5 Mar 24`, `2024-03-05 10:49:41,502`, or a date inside a sentence such as `Invoice dated 3rd of March 2024`. Use it when dates arrive from spreadsheets, emails, PDFs, web forms or logs in whatever format the sender used, and the next system wants one format.

It gives the same results as Python's [python-dateutil](https://github.com/dateutil/dateutil) (4.0.0) `dateutil.parser.parse`, the format-guessing parser most Python code uses. It is a Rust port of dateutil's parser: the same tokenizer, word tables (month and weekday names, AM/PM, `of`, `at`, `on`, ordinals), day/month/year resolution with `dayfirst` and `yearfirst`, fuzzy parsing, time zone handling and error messages, including dateutil's quirks. Python's Unicode letter and digit classes come from Python 3.12 (`tools/gen_tables.py`). dateutil is Copyright 2003-2011 Gustavo Niemeyer, 2012-2014 Tomi Pieviläinen, 2014-2016 Yaron de Leeuw, 2015- Paul Ganssle and the dateutil contributors, licensed under the BSD 3-Clause license and (for contributions after 2017-12-01) the Apache License 2.0 ([LICENSE-dateutil](LICENSE-dateutil)); this port follows its code closely.

## Input

One record or an array of records. By default the module reads the `date` field; name others with `fields`:

```json
{ "id": "INV-881", "invoice_date": "March 5th, 2024 5pm", "received": "Thu, 07 Mar 2024 09:14:02 -0500",
  "_options": { "fields": ["invoice_date", "received"] } }
```

| `_options` key | Meaning | Default |
|---|---|---|
| `fields` (or `field`) | The field or fields to read (dotted paths such as `order.placed_at` work), or `"*"` for every text value in the record | `"date"` |
| `into` | Where to write the results | `"dates"` |
| `list` | Read every item of this list field in one call (see below) | none |
| `dayfirst` | Read an ambiguous `01/05/09` as day first (1 May) instead of month first | `false` |
| `yearfirst` | Read an ambiguous `01/05/09` as year first (2001) | `false` |
| `fuzzy` | Skip words that aren't part of a date, so `Invoice dated 3rd of March 2024` works | `false` |
| `fuzzy_with_tokens` | Like `fuzzy`, and also return the skipped parts | `false` |
| `default` | The date (and time) that fills the parts the text leaves out, as `"2024-01-31"` or `"2024-01-31T09:00:00"`. dateutil uses today; see [No clock](#no-clock) | `"2000-01-01T00:00:00"` |
| `ignoretz` | Ignore time zones and offsets in the text and return a plain date and time | `false` |
| `tzinfos` | Time zone names and their UTC offsets in seconds, such as `{"EST": -18000, "EDT": -14400}`. `null` for a name gives a result without a zone | none |

## Output

```json
{
  "id": "INV-881",
  "invoice_date": "March 5th, 2024 5pm",
  "received": "Thu, 07 Mar 2024 09:14:02 -0500",
  "dates": {
    "invoice_date": { "parsed": true, "iso": "2024-03-05T17:00:00", "date": "2024-03-05", "time": "17:00:00",
                      "offset": null, "offset_seconds": null, "tz": null, "ambiguous": false, "filled": [] },
    "received": { "parsed": true, "iso": "2024-03-07T09:14:02-05:00", "date": "2024-03-07", "time": "09:14:02",
                  "offset": "-05:00", "offset_seconds": -18000, "tz": null, "ambiguous": false, "filled": [] }
  }
}
```

- `iso` is exactly what dateutil's result gives with `.isoformat()`: an offset is added when the text had a time zone. `date` and `time` are its two halves (`time` has `.ffffff` only when there are microseconds).
- `offset` and `offset_seconds` are the UTC offset, `tz` the zone name dateutil reports (`UTC` for `Z`, `UTC` and `GMT`; the name from `tzinfos`; `null` for a bare offset like `-0500`).
- `filled` lists what came from `default` instead of the text: `year`, `month`, `day`, and `time` when the text had no time of day.
- `ambiguous`: see below.
- With `fuzzy_with_tokens`, `skipped` lists the parts of the text that were not used.
- A field that isn't a date gives `"parsed": false` with dateutil's error and its type:

```json
{ "parsed": false, "error": "day is out of range for month: Feb 30 2024", "error_type": "ParserError" }
```

  The messages are dateutil's: `Unknown string format: ...`, `String does not contain a date: ...`, and out-of-range values (`month must be in 1..12: ...`, `hour must be in 0..23: ...`, `year 0 is out of range: ...`). Absurd numbers give the `OverflowError` Python gives, and a value that isn't text gives dateutil's `TypeError` (`Parser must be a string or character stream, not int`). One bad value never fails the record.
- A record without any of the named fields gives `"ok": false` and an error.

### Day or month first: the ambiguity flag

`05/03/24` is 5 March in most of the world and May 3 in the US. dateutil decides with `dayfirst` and `yearfirst`, and the module does the same. `ambiguous` is `true` when another `dayfirst`/`yearfirst` setting would read the same numbers as a different valid date, so the order came from the setting, not from the text. Route those records to a check, or set `dayfirst` per source.

| Text | Options | `date` | `ambiguous` |
|---|---|---|---|
| `05/03/24` | | 2024-05-03 | true |
| `05/03/24` | `dayfirst: true` | 2024-03-05 | true |
| `13/05/2024` | | 2024-05-13 | false (13 can't be a month) |
| `2024-03-05` | | 2024-03-05 | false |
| `5 Mar 2024` | | 2024-03-05 | false |
| `5 Mar 24` | | 2024-03-05 | true (`yearfirst` reads 2005-03-24) |

Dates that start with a year written with three or more digits (`2024-03-05`) count as year-month-day; dateutil's `dayfirst` would read them as year-day-month, which nobody writes. The flag is an addition: the date itself is always dateutil's.

### Sentences

```json
{ "date": "Invoice dated 3rd of March 2024", "_options": { "fuzzy_with_tokens": true } }
```

gives `"iso": "2024-03-03T00:00:00"` with `"skipped": ["Invoice dated ", " of ", " "]`. Without `fuzzy` the same text gives `Unknown string format`.

### Time zones

Offsets (`-0500`, `+05:30`, `Z`) are always read. Zone names are where dateutil is particular, and the module does the same:

- `UTC`, `GMT` and `Z` give `+00:00`.
- Any other name (`EST`, `PST`, `CET`) is not understood without `tzinfos`: the result has no offset, exactly as in dateutil, and has a `warning` with dateutil's UnknownTimezoneWarning text. With `"tzinfos": {"EST": -18000}`, `2024-03-05 10:00 EST` gives `2024-03-05T10:00:00-05:00` with `tz` `EST`.
- `GMT+3` gives `-03:00`: dateutil reads it POSIX-style as "my time plus 3 is GMT".
- dateutil also treats the machine's own zone names as local time. The module works as a machine set to UTC.

### Many records in one call

With `list`, every item of that list is read (objects use `fields`; plain strings are read as they are), and a summary is added:

```json
{ "rows": ["2024-03-05", "13/05/2024", "next week"], "_options": { "list": "rows" } }
```

```json
{
  "rows": [
    { "text": "2024-03-05", "parsed": true, "iso": "2024-03-05T00:00:00", "date": "2024-03-05", "time": "00:00:00", "offset": null, "offset_seconds": null, "tz": null, "ambiguous": false, "filled": ["time"] },
    { "text": "13/05/2024", "parsed": true, "iso": "2024-05-13T00:00:00", "date": "2024-05-13", "time": "00:00:00", "offset": null, "offset_seconds": null, "tz": null, "ambiguous": false, "filled": ["time"] },
    { "text": "next week", "parsed": false, "error": "Unknown string format: next week", "error_type": "ParserError" }
  ],
  "date_parser_summary": { "parsed": 2, "failed": 1, "ambiguous": 0 }
}
```

## No clock

A sandboxed module has no clock, so two things dateutil takes from today come from `default` instead:

- Missing parts are filled from it: `5pm` with `"default": "2026-12-10"` gives `2026-12-10T17:00:00`. A missing day past the end of the month falls back to the month's last day, as in dateutil (`Feb 2023` with default `2010-01-31` gives `2023-02-28`).
- Two-digit years are read as the year within 50 years of the default's year, as dateutil does with the current year: with `"default": "2026-12-10"`, `70` is 2070 and `77` is 1977.

Without `default` the module uses `2000-01-01T00:00:00`: missing parts come from that date and two-digit years fall in 1950-2049. To get exactly what dateutil returns on a given day, set `default` to that day's date (for example the run date from your flow). `filled` shows when the default was used.

## Use it in a Neblex flow

1. Download `date-parser.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `date-parser`.
3. Add a step that uses the module's **Run module** operation with your date fields in `fields` and, if dates can lack a year, the run date in `default`. Map `dates.<field>.iso` (or `date`) into the target, and route `parsed: false` and `ambiguous: true` records to a person with a Form step.

## Limits

- Results match python-dateutil 4.0.0: the tests compare 33,947 cases (every string in dateutil's own `test_parser.py` and the formats its tests build, 4,813 real-world formats generated from random dates, 3,706 random token and character combinations, and edge cases, across 13 option combinations) with the same ISO result, zone name, offset, skipped parts and warning, or the same exception type and message, for every case.
- dateutil is a heuristic. It reads most real formats correctly and some strings in surprising ways, exactly as here: `13pm` is 13:00, and a number next to a month name can be taken as the year (`25 03 Sep` is 2025-09-03). It does not understand relative dates (`next week`, `tomorrow`).
- English month and weekday names only, as dateutil's default `parserinfo`. Custom `parserinfo` word lists aren't available.
- `tzinfos` takes fixed offsets in seconds (between -86399 and 86399) or `null`, not tz database names or callables; daylight saving time isn't applied.
- `default` is a plain date or date and time, without an offset.

## Build and test

```sh
../build.sh date-parser
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/reference.py` regenerates `test/reference.json` from python-dateutil 4.0.0 in a `python:3.12-slim` container with `TZ=UTC`, using dateutil's `tests/test_parser.py` (copied in `test/inputs/`). `test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
