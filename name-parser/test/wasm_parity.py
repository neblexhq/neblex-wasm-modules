# Runs the built name-parser.wasm (wasmtime) over every name in test/reference.json with each
# model, in one list call per model, and compares tokens, labels, parts, name type and
# repeated-label errors with what Python probablepeople returned.
# Usage (from the module folder): python -I test/wasm_parity.py <path to name-parser.wasm>
import json, sys, wasmtime

ref = json.load(open("test/reference.json"))
engine = wasmtime.Engine()
store = wasmtime.Store(engine)
ex = wasmtime.Instance(store, wasmtime.Module.from_file(engine, sys.argv[1]), []).exports(store)


def call(obj):
    d = json.dumps(obj).encode()
    p = ex["alloc"](store, len(d))
    ex["memory"].write(store, d, p)
    r = ex["invoke"](store, p, len(d)) & 0xFFFFFFFFFFFFFFFF
    return json.loads(ex["memory"].read(store, r >> 32, (r >> 32) + (r & 0xFFFFFFFF)))


names = [c["input"] for c in ref["cases"]]
bad, checked = [], 0
for t in ["generic", "person", "company"]:
    out = call({"rows": names, "_options": {"list": "rows", "type": t, "include_tokens": True}})
    for c, row in zip(ref["cases"], out["rows"], strict=True):
        want, got = c[t], row["parsed_name"]
        checked += 1
        if not c["tokens"]:
            ok = got.get("error") == "no name"
        else:
            toks = [(x["token"], x["label"]) for x in got["tokens"]]
            ok = toks == list(zip(c["tokens"], want["labels"]))
            if "error" in want["tag"]:
                ok = ok and not got["parsed"] and got["repeated_label"] == want["tag"]["label"]
            else:
                ok = ok and got["parsed"] and list(got["parts"].items()) == list(want["tag"]["parts"].items()) and got["type"] == want["tag"]["type"]
        if not ok:
            bad.append((t, c["input"], got))
print(f"{checked} results ({len(names)} names x 3 models), {len(bad)} mismatches")
for b in bad[:10]:
    print(b)
sys.exit(1 if bad else 0)
