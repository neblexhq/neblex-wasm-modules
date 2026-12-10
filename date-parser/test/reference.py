"""Record what Python dateutil.parser.parse (python-dateutil 4.0.0) returns, for the Rust parity tests.

Run in python:3.12-slim with python-dateutil==4.0.0 and the local time zone UTC:
    docker run --rm -e TZ=UTC -v "$PWD":/src -w /src python:3.12-slim \
        sh -c "pip install -q python-dateutil==4.0.0 && python -I test/reference.py test/inputs/test_parser.py test/reference.json"

Cases: every string in dateutil's own tests/test_parser.py (and the strftime formats it builds),
real-world formats generated from random dates (US/EU numeric, ISO variants, RFC 2822, log
timestamps, ordinals, two-digit years, AM/PM, time zone names and offsets, compact forms, fuzzy
sentences), random token and character combinations, invalid strings and edge cases, each across
option combinations. Each case records datetime.isoformat(), tzname() and the UTC offset, the
skipped tokens (fuzzy_with_tokens) and any UnknownTimezoneWarning, or the exception type and
message.

The module has no clock, so the reference fixes what dateutil takes from it: `default` (missing
parts; 2000-01-01T00:00:00 when the case sets none) and the year two-digit years are read against
(parserinfo._year), which the module takes from the default's year.
"""
import ast
import datetime
import itertools
import json
import random
import sys
import time
import warnings

import dateutil
from dateutil.parser import parse, parserinfo

assert dateutil.__version__ == "4.0.0", dateutil.__version__
assert time.tzname == ("UTC", "UTC"), "run with TZ=UTC"

TZINFOS = {"BRST": -10800, "EST": -18000, "PST": -28800, "CET": 3600, "UTC": -28800, "XYZ": None, "IST": 19800, "ODD": 5}
D = "2003-09-25T00:00:00"
COMBOS = [
    {},
    {"default": "2026-12-10T00:00:00"},
    {"default": D},
    {"dayfirst": True, "default": D},
    {"yearfirst": True, "default": D},
    {"dayfirst": True, "yearfirst": True, "default": D},
    {"fuzzy": True, "default": D},
    {"fuzzy_with_tokens": True, "default": D},
    {"ignoretz": True, "default": D},
    {"tzinfos": TZINFOS, "default": D},
    {"default": "2010-01-31T09:30:15.250000"},
    {"dayfirst": True, "fuzzy": True, "default": "1999-02-28T23:59:59"},
    {"fuzzy_with_tokens": True, "tzinfos": TZINFOS, "yearfirst": True, "default": "1960-06-30T00:00:00"},
]


def run(text, opts):
    d = datetime.datetime.fromisoformat(opts.get("default", "2000-01-01T00:00:00"))
    info = parserinfo()
    info._year = d.year
    info._century = d.year // 100 * 100
    kw = {k: v for k, v in opts.items() if k in ("dayfirst", "yearfirst", "fuzzy", "fuzzy_with_tokens", "ignoretz", "tzinfos")}
    out = {"text": text, "options": opts}
    with warnings.catch_warnings(record=True) as w:
        warnings.simplefilter("always")
        try:
            r = parse(text, parserinfo=info, default=d, **kw)
            if opts.get("fuzzy_with_tokens"):
                r, skipped = r
                out["skipped"] = list(skipped)
            out["iso"] = r.isoformat()
            out["tz"] = r.tzname()
            off = r.utcoffset()
            out["offset"] = None if off is None else int(off.total_seconds())
        except Exception as e:  # noqa: BLE001 - every exception kind is part of the parity
            out = {"text": text, "options": opts, "error": [type(e).__name__, str(e)]}
    ws = [str(x.message) for x in w if x.category.__name__ == "UnknownTimezoneWarning"]
    if ws and "error" not in out:
        out["warning"] = ws[0]
    return out


def test_suite_strings(path):
    """Every string constant in dateutil's test_parser.py, plus the formats its tests build."""
    tree = ast.parse(open(path, encoding="utf-8").read())
    found = {n.value for n in ast.walk(tree) if isinstance(n, ast.Constant) and isinstance(n.value, str) and len(n.value) <= 120}
    actual = datetime.datetime(2003, 9, 25)
    for sep in ["-", " ", "/", "."]:
        for perm in itertools.chain.from_iterable(itertools.permutations(x) for x in itertools.product(["%Y"], ["%b", "%B"], ["%d", "%-d"])):
            found.add(actual.strftime(sep.join(perm)))
        found.add(datetime.datetime(2003, 9, 10).strftime(sep.join(["%d", "%m", "%Y"])))
        found.add(datetime.datetime(2010, 9, 3).strftime(sep.join(["%Y", "%m", "%d"])))
    return sorted(found)


MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]
DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]
TZNAMES = ["UTC", "GMT", "Z", "EST", "PST", "CET", "BRST", "IST", "JST", "AEST", "CEST", "EDT", "PDT", "XYZ"]
OFFSETS = ["+0000", "-0500", "+05:30", "+01", "-03:00", "+1000", "-0800", "+00:00", "-12", "+0545"]


def ordinal(n):
    return f"{n}{'th' if 10 <= n % 100 <= 20 else {1: 'st', 2: 'nd', 3: 'rd'}.get(n % 10, 'th')}"


def fill(rng, dt, pat):
    h12 = dt.hour % 12 or 12
    rep = {
        "{Y}": f"{dt.year:04d}", "{y}": f"{dt.year % 100:02d}", "{m}": f"{dt.month:02d}", "{-m}": str(dt.month),
        "{d}": f"{dt.day:02d}", "{-d}": str(dt.day), "{_d}": f"{dt.day:2d}", "{do}": ordinal(dt.day),
        "{b}": MONTHS[dt.month - 1][:3], "{B}": MONTHS[dt.month - 1], "{bu}": MONTHS[dt.month - 1][:3].upper(),
        "{a}": DAYS[dt.weekday()][:3], "{A}": DAYS[dt.weekday()],
        "{H}": f"{dt.hour:02d}", "{-H}": str(dt.hour), "{I}": f"{h12:02d}", "{-I}": str(h12),
        "{M}": f"{dt.minute:02d}", "{S}": f"{dt.second:02d}", "{f}": f"{dt.microsecond:06d}", "{f3}": f"{dt.microsecond // 1000:03d}",
        "{p}": "AM" if dt.hour < 12 else "PM", "{pl}": "am" if dt.hour < 12 else "pm", "{pd}": "a.m." if dt.hour < 12 else "p.m.",
        "{tz}": rng.choice(TZNAMES), "{off}": rng.choice(OFFSETS),
    }
    for k, v in rep.items():
        pat = pat.replace(k, v)
    return pat


PATTERNS = [
    # US / EU numeric
    "{m}/{d}/{Y}", "{-m}/{-d}/{Y}", "{d}/{m}/{Y}", "{m}/{d}/{y}", "{-m}/{-d}/{y}", "{d}.{m}.{Y}", "{d}.{m}.{y}", "{-d}.{-m}.{Y}",
    "{m}-{d}-{Y}", "{d}-{m}-{Y}", "{m}-{d}-{y}", "{Y}/{m}/{d}", "{y}/{m}/{d}", "{Y}.{m}.{d}", "{d} {m} {Y}", "{m} {d} {y}",
    # ISO variants
    "{Y}-{m}-{d}", "{Y}-{m}-{d}T{H}:{M}:{S}", "{Y}-{m}-{d}T{H}:{M}", "{Y}-{m}-{d}T{H}", "{Y}-{m}-{d} {H}:{M}:{S}",
    "{Y}-{m}-{d}T{H}:{M}:{S}.{f}", "{Y}-{m}-{d}T{H}:{M}:{S}Z", "{Y}-{m}-{d}T{H}:{M}:{S}.{f3}Z", "{Y}-{m}-{d}T{H}:{M}:{S}{off}",
    "{Y}-{m}-{d}T{H}:{M}:{S}.{f}{off}", "{Y}-{m}-{d} {H}:{M}:{S} {off}", "{Y}-{m}", "{Y}{m}", "{Y}-{m}-{d}T{H}:{M}:{S}z",
    # compact
    "{Y}{m}{d}", "{Y}{m}{d}T{H}{M}", "{Y}{m}{d}T{H}{M}{S}", "{Y}{m}{d}{H}{M}", "{Y}{m}{d}{H}{M}{S}", "{y}{m}{d}", "{y}{m}{d} {H}{M}{S}",
    "{Y}{m}{d}T{H}{M}{S}{off}", "{Y}{m}{d}T{H}{M}{S}.{f3}",
    # RFC 2822 email dates and other date commands
    "{a}, {d} {b} {Y} {H}:{M}:{S} {off}", "{a}, {-d} {b} {Y} {H}:{M}:{S} {tz}", "{d} {b} {Y} {H}:{M}:{S} {off}", "{a} {b} {_d} {H}:{M}:{S} {Y}",
    "{a} {b} {_d} {H}:{M}:{S} {tz} {Y}", "{a}, {d} {b} {y} {H}:{M}:{S} {off} ({tz})", "{a}, {d} {b} {Y} {H}:{M} {off}",
    # log timestamps
    "{Y}-{m}-{d} {H}:{M}:{S},{f3}", "[{d}/{b}/{Y}:{H}:{M}:{S} {off}]", "{d}/{b}/{Y}:{H}:{M}:{S} {off}", "{b} {_d} {H}:{M}:{S}",
    "{Y}/{m}/{d} {H}:{M}:{S}.{f3}", "{H}:{M}:{S}.{f3}", "{Y}-{m}-{d}T{H}:{M}:{S}.{f}+00:00", "{d}-{bu}-{Y} {H}:{M}:{S}",
    # words, ordinals, AM/PM
    "{B} {do}, {Y} {-I}{pl}", "{B} {-d}, {Y}", "{b} {-d}, {Y}", "{-d} {b} {y}", "{-d} {B} {Y}", "{do} of {B} {Y}", "the {do} of {B}, {Y}",
    "{A}, {B} {-d}, {Y}", "{a} {-d} {b} {Y}", "{A} {-I}:{M} {p}", "{-I}:{M} {p}", "{-I}{pl}", "{-I} {pl}", "{-I}:{M}{pd}", "{-I}:{M} {pd}",
    "{B} {Y}", "{b} {y}", "{b}-{d}-{Y}", "{d}-{b}-{Y}", "{d}-{b}-{y}", "{Y}-{b}-{d}", "{d}{bu}{Y}", "{b}. {-d}, {Y}", "{B} {-d}",
    "{-d} {b}", "{A}", "{a}", "{B}", "{H}:{M}", "{-H}:{M}:{S}", "{H}h{M}m{S}s", "{H}h{M}", "{-H}h", "{B} {do} {Y} at {-I}:{M}{pl}",
    "{B} {-d} {Y} {-I}:{M}:{S} {p} {tz}", "{b} {-d}, {Y}, {-I}:{M} {p} {off}", "{d}/{m}/{Y} {H}:{M}", "{m}/{d}/{Y} {-I}:{M} {p}",
    "{b} of {Y}", "{B} of {y}", "{Y} {B} {-d}", "{-d}. {B} {Y}", "'{y}", "{B} '{y}",
    # fuzzy sentences
    "Invoice dated {do} of {B} {Y}", "Meeting on {A} at {-I}{pl}", "Due: {Y}-{m}-{d} (net 30)", "Shipped {b} {-d}, {Y} via UPS",
    "Order #12345 placed on {m}/{d}/{y} by John", "Today is {B} {-d}, {Y} at {-H}:{M}:{S}{p}", "Received at {H}:{M} on {d}.{m}.{Y}",
    "Your appointment: {a} {d} {b} {Y} {-I}:{M} {p} {tz}", "Payment of 45 dollars due {B} {do}", "Log entry {Y}-{m}-{d}T{H}:{M}:{S}Z user admin",
    "Delivered {A}, {B} {do} around {-I} {pl}", "Expires end of {B} {Y}", "Call me at {-I}:{M} {pl} on the {do}", "Updated {d}/{m}/{Y} - see notes",
]

VOCAB = (["1", "3", "5", "12", "13", "24", "25", "31", "32", "45", "99", "100", "2024", "1999", "0", "00", "007", "123", "20240305",
          "240305", "1730", "173000", "202403051730", "20240305173000", "3.5", "12.30", "10,5", "1.2.3", "99999999999"]
         + ["Jan", "March", "SEPT", "sep", "Sept.", "dec", "Mon", "Tuesday", "thu", "Sun"]
         + ["am", "pm", "AM", "PM", "a.m.", "p.m.", "a", "p", "T", "Z", "z", "UTC", "GMT", "EST", "BRST", "CET", "XYZ", "ABCDEF"]
         + [" ", " ", " ", "-", "/", ".", ",", ":", ":", "+", "-", "(", ")", "'", ";"]
         + ["of", "the", "at", "on", "and", "st", "nd", "rd", "th", "h", "m", "s", "hours", "minutes", "AD", "foo", "x", "due", "Invoice"]
         + ["١٢", "٢٠٢٤", "²", "é", " ", "Ｍａｒ", "ß", "nan", "inf", "Infinity", "\x00", "\t", "K", "İ", "１２"])

EDGE = [
    "", " ", "   ", "hello", "today", "now", "32/13/2024", "2024-02-30", "Feb 29 2023", "Feb 29 2024", "29 Feb", "25:00", "13pm", "0:00 PM",
    "12 am", "12 pm", "0 am", "13 am", "0000-01-01", "0001-01-01", "9999-12-31", "10000-01-01", "Sat Dec 9999", "Fri Dec 9999",
    "Mon 9999-12-31", "99999999999 Jan 1", "Jan 1 99999999999", "Jan 1 9999999999999999999999", "Jan 1 2147483648", "Jan 1 2147483647",
    "13/99999999999999999999/1", "10:00 +123456789012345678901234567890:00", "10:00 +1234567890:00", "10:00 +25:00", "10:00 -25:00",
    "10:00 +9999", "10:00 +30000000000:00", "10:00 -30000000001:30", "10:00 +60000000000:00", "10:00 -0300 (BRST)", "10:00 +0300 (XYZW)",
    "1" * 400 + ":00", "123456789012345678901234567890:00", "99999999999:00", "3000000000:00", "1.99999999999999999999999999999h",
    "1" * 30 + ".5h", "1" * 28 + ".5h", "1" * 29 + "h", "10:00.12345678901234567890123456789999", "10:59.9999999999999999999999999999999",
    "10:30.5", "10h30.25m", "4.5h", "36.75m", "nan", "Infinity", "inf", "NaN 2024", "10:00 UTC", "10:00 GMT", "10:00 Z", "10:00 z",
    "10:00 EST", "10:00 UTC+3", "10:00 GMT-5", "10:00 BRST+0", "10:00 BRST-3", "10:00 UTC +0300", "10:00 utc", "10:00 Utc",
    "45-123456789012345678901234567890123456789012345", "1: test", "Nan", "١٢/٠٣/٢٠٢٤", "²/3/2024", "Kan 3", "Jan of 05", "Jan of ²",
    "Sep of 03", "3 Jan of 2024", "12:00 am pm", "10 a", "a 10", "10 h 30", "10 30 h", "5 m 4", "1 2 3 4", "2024 2025", "Jan Feb",
    "Jan-Feb", "Jan-", "2024-", "2024-01-", "01-Jan-", "01-Foo-2024", "2024/Jan/05", "05.Jan.2024", "Jan.05.2024", "Jan/05/2024/06",
    "12:30:45.1234567", "12:30:45.", "12:30:", "12:", ":30", "T10:30", "10:30T", "2024-03-05T", "20240305T", "T20240305",
    "2024-03-05 10:30:45 +05:30 extra", "05/03/2024 extra words", "\x00", "2024\x00-03-05", "2024 - 03 - 05", "  2024-03-05  ",
    "1st", "2nd of", "the 3rd", "5th of March", "March 5th", "Mar5", "5Mar2024", "2024Mar5", "March5,2024", "1/2", "1/2/3", "1/2/3/4",
    "100", "1000", "10000", "123456789", "12345", "1234567", "0.5", "5.", ".5", "1,234", "12,34", "1.5.2024", "2024.5", "10:00:60",
    "10:60", "24:00", "23:59:59.999999", "23:59:59.9999995", "2024-03-05T10:30:00+24:00", "2024-03-05T10:30:00-23:59", "10:00 +0060",
    "10:00 -12345", "10:00 + 0300", "10:00 +", "10:00 -", "10:00 (EST)", "10:00 - 0300 (EST)", "4pm EST", "4pm EST+5", "4pm ABCDEF",
    "4pm ESTX", "4 pm est", "Midnight", "noon", "Tues", "Thurs", "Wed.", "Mo", "MON", "monday 5", "Sunday, 2024", "Mon Tue",
    "2024-W10", "2024-065", "--03-05", "2024-03-05/2024-03-06", "5 March 2024 5 March 2024", "March 2024 March", "12 h 30 m 15 s",
    "12h30m15.5s", "1.5s", "30 s", "s 30", "h", "m", "10 s 20", "01h02s", "01m02h", "01h02m03", "11pm11am", "11:00 pm a",
]


def random_tokens(rng, n):
    out = []
    for _ in range(n):
        k = rng.randint(1, 8)
        sep = rng.choice(["", " ", " ", ""])
        out.append(sep.join(rng.choice(VOCAB) for _ in range(k)))
    return out


def random_chars(rng, n):
    alpha = "0123456789 -/.:,TZ+apmAPMJanFebMarchSept"
    return ["".join(rng.choice(alpha) for _ in range(rng.randint(1, 20))) for _ in range(n)]


def random_dt(rng):
    year = rng.choice([rng.randint(1950, 2049)] * 6 + [rng.randint(1, 9999), rng.randint(1900, 2100)])
    month = rng.randint(1, 12)
    day = rng.randint(1, [31, 29 if year % 4 == 0 and (year % 100 or year % 400 == 0) else 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1])
    small = rng.random() < 0.3
    return datetime.datetime(year, month, day if not small else rng.randint(1, min(day, 12)), rng.randint(0, 23), rng.randint(0, 59),
                             rng.randint(0, 59), rng.choice([0, rng.randint(0, 999999)]))


def main():
    rng = random.Random(20261210)
    suite = test_suite_strings(sys.argv[1])
    generated = []
    for pat in PATTERNS:
        for _ in range(45):
            generated.append(fill(rng, random_dt(rng), pat))
    generated = list(dict.fromkeys(generated))
    rnd = list(dict.fromkeys(random_tokens(rng, 2500) + random_chars(rng, 1500)))
    cases, seen = [], set()

    def add(label, text, opts):
        key = (text, json.dumps(opts, sort_keys=True))
        if key not in seen:
            seen.add(key)
            c = run(text, opts)
            c["label"] = label
            cases.append(c)

    for t in suite:
        for o in COMBOS:
            add("dateutil-tests", t, o)
    for t in EDGE:
        for o in COMBOS:
            add("edge", t, o)
    for t in generated:
        add("real-world", t, COMBOS[0])
        add("real-world", t, COMBOS[1])
        for o in rng.sample(COMBOS[2:], 2):
            add("real-world", t, o)
    for t in rnd:
        add("random", t, COMBOS[0])
        add("random", t, rng.choice(COMBOS[2:]))
    meta = {"dateutil": dateutil.__version__, "python": sys.version.split()[0], "tz": "UTC", "cases_n": len(cases)}
    with open(sys.argv[2], "w", encoding="utf-8") as f:
        f.write('{"meta": ' + json.dumps(meta) + ',\n"cases": [\n')
        f.write(",\n".join(json.dumps(c, ensure_ascii=False) for c in cases))
        f.write("\n]}\n")
    ok = sum("error" not in c for c in cases)
    print(f"{len(cases)} cases ({ok} parsed, {len(cases) - ok} errors): suite {len(suite)} strings, edge {len(EDGE)}, generated {len(generated)}, random {len(rnd)}")


main()
