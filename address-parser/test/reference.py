# Writes test/reference.json from the Python usaddress library (pip install usaddress==0.5.16).
# Inputs: usaddress's own held-out test sets (measure_performance/test_data), 1,000 addresses from
# its messier synthetic OpenStreetMap set, the real addresses in training/unparseable.csv, and our
# edge cases. For every address it records the tokens and labels (usaddress.parse), the tagged
# result (usaddress.tag) or its RepeatedLabelError, and, for the first 50, the exact model
# attributes python-crfsuite builds for each token.
import csv, json, random, xml.etree.ElementTree as ET
import pycrfsuite, usaddress

def xml_addresses(path):
    return ["".join(a.itertext()) for a in ET.parse(path).getroot()]

inputs = []
for f in ["labeled", "multi_word_state_addresses", "simple_address_patterns", "us50_test_tagged"]:
    inputs += xml_addresses(f"test/inputs/{f}.xml")
osm = xml_addresses("test/inputs/synthetic_osm_data.xml")
inputs += random.Random(7).sample(osm, 1000)
with open("test/inputs/unparseable.csv", newline="") as fh:
    inputs += [row[0] for row in csv.reader(fh) if row]
inputs += [
    "", "   ", "123", "#", "&", "½", "1600 Pennsylvania Ave NW, Washington, DC 20500",
    "Apt 4B, 123 N. Main St., Springfield IL 62704", "P.O. Box 4411, Austin TX 78701",
    "PO BOX 123 ANYTOWN NY 10001-0001", "Broadway & W 42nd St, New York, NY",
    "corner of Main St and 2nd Ave", "123 Main St &amp; 456 Oak Ave", "123 Main St &#38; Elm",
    "(Rear) 12 1/2 Elm Street", "12½ Elm Street", "Café Rouge, 45 Rue St., New Orléans LA",
    "123 MAIN ST\nSPRINGFIELD IL", "123 Main St;; Suite 200,, Boston, MA",
    "One World Trade Center, Suite 8500, New York, NY 10007", "Attn: Accounts Payable, 500 W Georgia St",
    "123 1/2 N. 4th St. Apt. #3, Fargo, ND 58102", "Rural Route 2 Box 15, Lincoln NE",
    "this is not an address at all", "ÉCOLE 12 ÎLE ST", "1000 Σ St", "123_Main St", "123 Main St.,",
    "1 Infinite Loop Cupertino CA 95014", "c/o Jane Doe 77 Mass Ave Cambridge MA 02139",
]

seqs = usaddress.tokens2features
out = []
for i, s in enumerate(inputs):
    parsed = usaddress.parse(s)
    rec = {"input": s, "tokens": [t for t, _ in parsed], "labels": [l for _, l in parsed]}
    try:
        parts, kind = usaddress.tag(s)
        rec["tag"] = {"parts": parts, "type": kind}
    except usaddress.RepeatedLabelError as e:
        rec["tag"] = {"error": "repeated"}
    if i < 50 and rec["tokens"]:
        rec["attrs"] = [list(item.items()) for item in pycrfsuite.ItemSequence(usaddress.tokens2features(rec["tokens"])).items()]
    out.append(rec)

json.dump({"usaddress": "0.5.16", "python_crfsuite": pycrfsuite.__version__ if hasattr(pycrfsuite, "__version__") else "0.9.12", "cases": out}, open("test/reference.json", "w"), ensure_ascii=False)
print(len(out), "addresses,", sum(len(r["tokens"]) for r in out), "tokens,", sum("error" in r["tag"] for r in out), "repeated-label errors")
