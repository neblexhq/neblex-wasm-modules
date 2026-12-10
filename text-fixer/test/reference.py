"""Record what Python ftfy 6.3.1 does, for the Rust parity tests.

Run in python:3.12-slim with ftfy==6.3.1:
    python test/reference.py <ftfy tests/test_cases.json> test/reference.json

Cases: ftfy's own test cases, multilingual text garbled through every single-byte encoding ftfy
knows (one and two layers), text with the other problems ftfy fixes, and random strings built from
the characters mojibake is made of. Each case records fix_text, the steps fix_and_explain reports
for each line, and fix_encoding. Strings with lone surrogates are skipped (JSON can't carry them).
"""
import json
import random
import sys

import ftfy
import ftfy.bad_codecs  # noqa: F401  registers sloppy-windows-*
from ftfy import TextFixerConfig, fix_and_explain, fix_encoding, fix_text

SENTENCES = [
    "Café crème brûlée à la carte",
    "Don’t say “never” — it’s “maybe”…",
    "Smörgåsbord für Österreich, Zürich und Göteborg",
    "Łódź, Kraków, Gdańsk i Wrocław są piękne",
    "Příliš žluťoučký kůň úpěl ďábelské ódy",
    "Árvíztűrő tükörfúrógép",
    "Москва — столица России, «Привет»",
    "Ελληνικά: Καλημέρα κόσμε",
    "İstanbul’da çay içmek güzeldir, ğüşıöç",
    "Rīga, Vilnius ir Tallinn — ąčęėįšųūž",
    "naïve résumé, coöperate, façade, señor, piñata",
    "Price: €12.50 (was £15) — 20% off ™ ©",
    "日本語のテキスト、中文文本",
    "emoji 😀 and music 🎵 and ✓ check",
    "Ångström, Æsir, Øresund, Þór",
    "São Paulo, Brasília, Florianópolis",
    "¿Qué tal? ¡Muy bien! Mañana",
    "a non-breaking space and a soft­hyphen",
    "Résumé — “quoted” ‘single’ • bullet ½ ¼ ¾ °C",
    "Владимир Путин’s “Ελλάδα”",
]

ENCODINGS = ["latin-1", "sloppy-windows-1252", "sloppy-windows-1251", "sloppy-windows-1250",
             "sloppy-windows-1253", "sloppy-windows-1254", "sloppy-windows-1257", "iso-8859-2",
             "macroman", "cp437", "windows-1252"]

OTHER = [
    "&lt;tag&gt; &amp; &eacute;t&eacute; &#233; &#x263a; &#0; &#128; &#x110000; &#55296; &bogus;",
    "<p>caf&eacute;</p> &amp; more",
    "&amp;amp; &Amp; &AMP; &NotARealEntity; &#;&#x; &#12a;",
    "ﬁnancial ﬂow ﬀ ﬃ ﬄ ﬅ ﬆ",
    "ＦＵＬＬＷＩＤＴＨ　ｔｅｘｔ　１２３！",
    "line one\r\nline two\rline three four five\u0085six",
    "\x1b[31mred\x1b[0m and \x1b[1;32mbold green\x1b[m done \x1b[",
    "bell\x07 null\x00 del\x7f bom﻿ zwnj‌ tab\t ok",
    "é ä ñ 각 Å Ạ̊",
    "quotes “double” ‘single’ ‛‟ ʼ",
    "C1: \x80 \x93 \x94 \x9f",
    "\x9cmixed\x80 with Ã©",
    "",
    "plain ASCII text stays as it is",
    "first line ok\nsecond line CafÃ©\nthird line Ã¼ber\n",
]

POOL = (
    "".join(chr(c) for c in range(0xa0, 0x100))
    + "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ"
    + "ВГРСвЂЎўЁЄЇІіґ№јЅѕЉЊЋЌЍЎЏабвгдежзийклмнопрстуфхцчшщъыьэюя"
    + "ΒΓΞΟβΆΈΉΊΌΎΏαβγδεζηθ"
    + "ĂăĄąĆćČčĎďĐđĘęĚěĹĺĽľŁłŃńŇňŐőŔŕŘřŚśŞşŠšŢţŤťŮůŰűŹźŻżŽž"
    + "ĞğİıŞşāēīūĀĒĪŪņļķģ"
    + "√±∂†≠≤≥¥µø≈°¢πÄìîïòôúùûóåç"
    + "─│┌┐└┘├┤┬┴┼═║╔╗╚╝░▒▓█"
    + "abcdeABCDE .,?!;:'\"-()[]{}0123456789 \n"
)


def has_surrogate(s):
    return any(0xD800 <= ord(c) <= 0xDFFF for c in s)


def garble(s, enc):
    try:
        return s.encode("utf-8").decode(enc)
    except UnicodeDecodeError:
        return None


def explain_lines(text, config):
    """fix_and_explain per line, the way fix_text splits."""
    steps, pos, out = [], 0, []
    while pos < len(text):
        brk = text.find("\n", pos) + 1 or len(text)
        seg = text[pos:brk]
        if config.unescape_html == "auto" and "<" in seg:
            config = config._replace(unescape_html=False)
        fixed, st = fix_and_explain(seg, config)
        out.append(fixed)
        steps.extend([list(x) for x in st])
        pos = brk
    return "".join(out), steps


CONFIGS = [
    {},
    {"unescape_html": False},
    {"unescape_html": True},
    {"fix_encoding": False},
    {"uncurl_quotes": False, "fix_line_breaks": False},
    {"fix_latin_ligatures": False, "fix_character_width": False},
    {"remove_terminal_escapes": False, "remove_control_chars": False},
    {"normalization": None},
]


def main():
    tests = json.load(open(sys.argv[1], encoding="utf-8"))
    texts = []
    for t in tests:
        texts.append(("ftfy-test: " + t["label"], t["original"]))
    for s in SENTENCES:
        texts.append(("clean", s))
        for e1 in ENCODINGS:
            g = garble(s, e1)
            if g is None:
                continue
            texts.append((f"garbled {e1}", g))
            for e2 in ["sloppy-windows-1252", "latin-1", "sloppy-windows-1251", "macroman"]:
                g2 = garble(g, e2) if all(ord(c) < 0x110000 for c in g) else None
                if g2 is not None:
                    texts.append((f"garbled {e1} then {e2}", g2))
    for s in OTHER:
        texts.append(("other", s))
    rnd = random.Random(20261210)
    for _ in range(3000):
        n = rnd.randint(1, 14)
        texts.append(("random", "".join(rnd.choice(POOL) for _ in range(n))))
    # Random fragments of garbled text, mixed with clean text (decode_inconsistent_utf8).
    for _ in range(1000):
        s = rnd.choice(SENTENCES)
        g = garble(s, rnd.choice(["sloppy-windows-1252", "sloppy-windows-1251", "macroman", "latin-1"]))
        if g is None:
            continue
        a, b = sorted(rnd.sample(range(len(g) + 1), 2))
        texts.append(("mixed", s[: rnd.randint(0, len(s))] + " " + g[a:b] + " " + rnd.choice(SENTENCES)))

    cases, skipped = [], 0
    for label, text in texts:
        if has_surrogate(text):
            skipped += 1
            continue
        configs = CONFIGS if label in ("other", "clean") or label.startswith("ftfy-test") else [{}]
        for opts in configs:
            cfg = TextFixerConfig(**opts)
            fixed = fix_text(text, **opts)
            efixed, steps = explain_lines(text, cfg)
            enc = fix_encoding(text) if not opts else None
            if has_surrogate(fixed) or has_surrogate(efixed) or (enc is not None and has_surrogate(enc)):
                skipped += 1
                continue
            c = {"label": label, "text": text, "options": opts, "fixed": fixed, "steps": steps}
            if efixed != fixed:
                c["explain_fixed"] = efixed
            if enc is not None:
                c["fix_encoding"] = enc
            cases.append(c)
    json.dump({"ftfy": ftfy.__version__, "python": sys.version.split()[0], "skipped_surrogates": skipped,
               "cases": cases}, open(sys.argv[2], "w", encoding="utf-8"), ensure_ascii=False, indent=0)
    print(f"{len(cases)} cases, {skipped} skipped (surrogates), "
          f"{sum(c['fixed'] != c['text'] for c in cases)} changed")


main()
