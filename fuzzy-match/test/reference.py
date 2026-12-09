"""Writes test/reference.json: scores from Python RapidFuzz for the Rust parity test.
Run: docker run --rm -v "$PWD":/w -w /w python:3.12-slim sh -c 'pip -q install rapidfuzz && python -I test/reference.py'
"""
import json, random, rapidfuzz
from rapidfuzz import fuzz, process, utils
from rapidfuzz.distance import Levenshtein, Jaro, JaroWinkler

SCORERS = {
    "ratio": fuzz.ratio, "partial_ratio": fuzz.partial_ratio,
    "token_sort_ratio": fuzz.token_sort_ratio, "token_set_ratio": fuzz.token_set_ratio,
    "token_ratio": fuzz.token_ratio, "partial_token_sort_ratio": fuzz.partial_token_sort_ratio,
    "partial_token_set_ratio": fuzz.partial_token_set_ratio, "partial_token_ratio": fuzz.partial_token_ratio,
    "WRatio": fuzz.WRatio, "QRatio": fuzz.QRatio,
    "levenshtein": lambda a, b: Levenshtein.normalized_similarity(a, b) * 100,
    "jaro": lambda a, b: Jaro.similarity(a, b) * 100,
    "jaro_winkler": lambda a, b: JaroWinkler.similarity(a, b) * 100,
}

pairs = [
    ("", ""), ("", "abc"), ("abc", ""), ("a", "a"), ("a", "b"), ("ab", "ba"),
    ("John Smith", "Smith, John"), ("john smith", "smith john"), ("Jon", "John"),
    ("Acme Corp.", "ACME Corporation"), ("acme corp", "acme corporation"),
    ("acme", "acme corporation inc"), ("Acme Corporation", "Acme Tools Ltd"),
    ("new york mets", "new york meats"), ("new york mets vs atlanta braves", "atlanta braves vs new york mets"),
    ("fuzzy wuzzy was a bear", "wuzzy fuzzy was a bear"), ("fuzzy was a bear", "fuzzy fuzzy was a bear"),
    ("this is a test", "this is a test!"), ("MARTHA", "MARHTA"), ("DIXON", "DICKSONX"), ("DWAYNE", "DUANE"),
    ("Müller GmbH", "Mueller GmbH"), ("Société Générale", "Societe Generale"), ("北京大学", "北京"),
    ("SKU-10442", "SKU-10424"), ("SKU-10442", "SKU-88017"), ("hello", "hello world hello"),
    ("Initech, L.L.C.", "Initech LLC"), ("Umbrela Health", "Umbrella Health"),
    ("the quick brown fox jumps over the lazy dog " * 2, "quick brown fox"),
    ("a" * 70, "a" * 65 + "b" * 5), ("abcdefghij" * 8, "xyz abcdefghij abcdefghij"),
    ("International Business Machines Corporation", "IBM Corp"),
    ("aaa bbb ccc", "ccc bbb aaa ddd"), ("aaa aaa bbb", "aaa bbb"), ("x y z", "a b c"),
]
rnd = random.Random(20261209)
alpha = "abcde fgh"
for _ in range(400):
    la, lb = rnd.randint(0, 40), rnd.randint(0, 90)
    pairs.append(("".join(rnd.choice(alpha) for _ in range(la)), "".join(rnd.choice(alpha) for _ in range(lb))))
for _ in range(60):  # long needles (> 64 characters) for partial_ratio
    la, lb = rnd.randint(65, 120), rnd.randint(65, 200)
    pairs.append(("".join(rnd.choice("abcd ") for _ in range(la)), "".join(rnd.choice("abcd ") for _ in range(lb))))

cases = [{"a": a, "b": b, "scores": {n: f(a, b) for n, f in SCORERS.items()}} for a, b in pairs]

processed = [{"in": s, "out": utils.default_process(s)} for s in
             ["Acme, Inc.", "  Hello_World!! ", "Müller-Lüdenscheid GmbH", "ÉCOLE", "a\tb\nc", "", "--", "O'Brien & Sons", "İstanbul"]]

vendors = ["Acme Corporation", "Apex Manufacturing", "Acme Tools Ltd", "Initech LLC", "Umbrella Health",
           "Globex International", "Acme Corp", "Initrode", "Vandelay Industries", "Wayne Enterprises"]
extract = []
for q in ["ACME Corp.", "initech l.l.c.", "Umbrela", "Wayne", "vandelay import export", "zzz", "acme"]:
    for scorer in ["WRatio", "token_sort_ratio", "token_set_ratio", "partial_ratio", "ratio"]:
        for cutoff, limit in [(0, 5), (80, 3), (0, 0)]:
            res = process.extract(q, vendors, scorer=getattr(fuzz, scorer), processor=utils.default_process,
                                  score_cutoff=cutoff, limit=None if limit == 0 else limit)
            extract.append({"input": {"query": q, "choices": vendors,
                                      "_options": {"scorer": scorer, "score_cutoff": cutoff, "limit": limit}},
                            "expected": [[c, s] for c, s, _ in res]})

with open("test/reference.json", "w") as f:
    json.dump({"rapidfuzz": rapidfuzz.__version__, "cases": cases, "processed": processed, "extract": extract}, f, ensure_ascii=False)
print("rapidfuzz", rapidfuzz.__version__, len(cases), "pairs", len(extract), "extract cases")
