# Writes test/reference.json from the Python probablepeople library (pip install probablepeople==0.5.6,
# which brings python-crfsuite 0.9.12 and DoubleMetaphone 1.2). Run from the module folder.
# Inputs: probablepeople's own labeled training and test data (name_data/labeled/*.xml,
# tests/test_data_labeled.xml), its unlabeled "tricky" Chicago employee names, 1,000 names from
# its Georgia campaign finance list, and our messy real-world-style names and edge cases.
# For every name and each of the three models (generic, person, company) it records the tokens,
# the labels (probablepeople.parse), the tagged result (probablepeople.tag) or its
# RepeatedLabelError; for the first 40 names and every name of our own, the exact model
# attributes python-crfsuite builds for each token; and the Double Metaphone codes of every
# distinct token and of 3,000 names from probablepeople's name table.
import csv, json, random, re, xml.etree.ElementTree as ET
import probablepeople as pp
import pycrfsuite
from doublemetaphone import doublemetaphone
from probablepeople.ratios import ratios


def xml_names(path):
    return ["".join(n.itertext()).strip() for n in ET.parse(path).getroot()]


def csv_names(path):
    with open(path, newline="") as fh:
        return [row[0] for row in csv.reader(fh) if row]


inputs = []
for f in ["person_labeled", "company_labeled", "test_data_labeled"]:
    inputs += xml_names(f"test/inputs/{f}.xml")
inputs += csv_names("test/inputs/unlabeled_tricky_chi_gov_names.csv")
inputs += random.Random(7).sample(csv_names("test/inputs/unlabeled_ga_campaign_finance_names.csv"), 1000)

ours = [
    # Titles, suffixes, nicknames, initials, "Last, First".
    "Dr. Jane A. Smith", "Mr. John Smith Jr.", "Mrs. Mary O'Brien-Jones", "Ms Pat Lee", "Prof. Alan Turing, PhD",
    "Rev. Martin Luther King, Jr.", "Hon. Ruth Bader Ginsburg", "Sir Elton John", "Capt. James T. Kirk", "Sgt. Pepper",
    "Robert \"Bob\" Belcher", "Robert 'Bob' Belcher", "Robert (Bob) Belcher", "William “Bill” Gates III", "Elizabeth 'Liz' Taylor-Burton",
    "Smith, John", "Smith, John A.", "SMITH, JOHN A", "Smith Jr., John", "Garcia Marquez, Gabriel", "de la Cruz, Juan",
    "J. R. R. Tolkien", "J.R.R. Tolkien", "T.S. Eliot", "e. e. cummings", "John F. Kennedy", "John Fitzgerald Kennedy",
    "Henry Ford II", "Pope John Paul II", "Louis XIV", "John Smith, Esq.", "John Smith, M.D.", "John Smith CPA", "Jane Doe RN BSN",
    "Mary-Kate Olsen", "Jean-Luc Picard", "Anne-Marie O'Neil", "D'Angelo Russell", "Shaquille O'Neal", "Conan O’Brien",
    # Couples and households.
    "John & Jane Smith", "John and Jane Smith", "Mr. and Mrs. John Smith", "Mr & Mrs John Smith", "John Smith and Jane Doe",
    "John Smith & Jane Doe-Smith", "The Smith Family", "Bob and Carol and Ted and Alice", "Jane Smith & Bob", "Drs. Jane and John Smith",
    # Companies and legal suffixes.
    "Acme Widgets, Inc.", "Acme Widgets Inc", "Smith & Sons LLC", "Smith and Sons, L.L.C.", "The Boeing Company", "Johnson & Johnson",
    "AT&T Corp.", "Ernst & Young LLP", "Deutsche Bank AG", "Société Générale S.A.", "Toyota Motor Corporation", "Siemens GmbH",
    "Bob's Burgers", "ABC Holdings Ltd. d/b/a XYZ Trading", "John Smith d/b/a Smith Plumbing", "Smith Plumbing c/o John Smith",
    "Friends of Jane Doe", "Committee to Elect John Smith", "Jane Doe for Congress", "John Smith AKA Johnny Smith", "Acme Corp aka Acme Widgets",
    "First National Bank of Chicago", "Bank of America, N.A.", "Chicago Public Schools District 299", "Local 150 IUOE", "Walmart Store #1234",
    "International Business Machines Corporation (IBM)", "McDonald's Corporation", "Ben & Jerry's Homemade Holdings Inc.", "3M Company", "7-Eleven, Inc.",
    "Next Level LLC", "NEXTEL Communications", "Nexter Group", "John Nextor", "Previous Holdings Co",
    # All caps, lower case, extra spaces, punctuation.
    "JOHN SMITH", "john smith", "  John   Smith  ", "John\tSmith", "John\nSmith", "John,Smith", "John;Smith", "Smith ,John", "John Smith,,",
    "JOHN Q. PUBLIC", "MCDONALD, RONALD", "MacArthur, Douglas", "van der Berg, Pieter", "Ludwig van Beethoven", "Vincent van Gogh",
    "Otto von Bismarck", "Leonardo da Vinci", "Charles de Gaulle", "Oscar De La Hoya", "Juan Carlos de la Fuente",
    # Non-English names.
    "José María García-López", "François Hollande", "Søren Kierkegaard", "Björk Guðmundsdóttir", "Zoë Saldaña", "Nuñez, Ramón",
    "Çelik, Ayşe", "İsmail Yılmaz", "Łukasz Żółć", "Dvořák, Antonín", "Mao Zedong", "Xi Jinping", "Nguyễn Văn An", "Kim Jong-un",
    "Abd al-Rahman ibn Khaldun", "Mohammed bin Salman", "Hiroshi Tanaka", "Siddhartha Gautama", "Aleksandr Solzhenitsyn",
    "Владимир Петрович Иванов", "Иванов, Сергей", "ΣΟΦΙΑ ΠΑΠΑΔΟΠΟΥΛΟΥ", "Σοφία Παπαδοπούλου", "毛泽东", "山田 太郎", "김 민준",
    "राहुल गांधी", "محمد علي", "Ǆemal Ǉubić", "Straße, Hans", "Ðoković, Novak", "Ørsted A/S",
    # Phonetic oddities for Double Metaphone.
    "Caesar Chavez", "Michael Schmidt", "Thomas Wright", "Xavier Zhao", "Gnocchi Knight", "Pneumatic Psmith", "Hugh Laughlin",
    "Focaccia Bacchus", "Bellocchio McClellan", "Jose San Jacinto", "Cabrillo Gallegos", "Rogier Hochmeier", "Filipowicz Wasserman",
    "Breaux Zhang", "Czerny Sugar", "Ghislane Ghiradelli", "Edgar Edge", "Tagliaro Biaggi", "Wachtler Wechsler Tichner", "Arnow Arnoff",
]
edge = [
    "", " ", "  \t ", ",", ".", "&", "#", "@", "/", "c/o", "C/O", "-", "'", '""', "()", "...", "&&&", "#1", "@@ @@", "a/b/c",
    "12345", "John Smith 3rd", "John Smith 2", "J", "J.", "Mr.", "Jr.", "And", "and", "&amp;", "o/c", "x", "_", "__init__",
    "belcher,bob", "bob foo-bar", "foo  bar", "foo bar ", " foo bar", "bob b.", "bob b., jr", "bob b. jr", "robert 'bob' belcher",
    'robert "bob" belcher', "mr & mrs", "same c/o me", "same o/c me", "robert (bob) belcher", "robert(bob) belcher", "robert (bob)belcher",
    "''bob''", "((bob))", "\"'(bob)'\"", "bob's", "bobs'", "o'", "'o", "rock'n'roll", "a.b.c.d.e.f.g", "e.g.", "U.S.A. Inc.",
    "½ Smith", "John Smith ²", "Ⅻ Louis", "Ⅻ", "ﬁnn ﬂynn", "ＪＯＨＮ ＳＭＩＴＨ", "K Smith", "ſmith", "🙂 John Smith",
    "a" * 300, " ".join(["John"] * 60), "Smith-" * 40 + "Jones", "Xx" * 40, "Wicz" * 20, ("Mary Ann Smith " * 20).strip(),
]
inputs += ours + edge
inputs = list(dict.fromkeys(inputs))
own = set(ours + edge)

TYPES = ["generic", "person", "company"]


def tagged(s, t):
    try:
        parts, kind = pp.tag(s, t)
        return {"parts": parts, "type": kind}
    except pp.RepeatedLabelError as e:
        return {"error": "repeated", "label": re.search(r"UNCERTAIN LABEL:  (.*)", e.message).group(1)}


out = []
words = {}
for i, s in enumerate(inputs):
    tokens = pp.tokenize(s)
    rec = {"input": s, "tokens": tokens}
    for t in TYPES:
        parsed = pp.parse(s, t)
        assert [tok for tok, _ in parsed] == tokens
        rec[t] = {"labels": [label for _, label in parsed], "tag": tagged(s, t)}
    if tokens and (i < 40 or s in own):
        rec["attrs"] = [list(item.items()) for item in pycrfsuite.ItemSequence(pp.tokens2features(tokens)).items()]
    for tok in tokens:
        words[pp.tokenFeatures(tok)["nopunc"]] = None
    out.append(rec)

extra = random.Random(7).sample(sorted(ratios), 3000)
extra += ["caesar", "chianti", "michael", "chemistry", "chorus", "chore", "orchestra", "architect", "orchid", "mchugh", "czerny",
          "wicz", "focaccia", "mcclellan", "bellocchio", "bacchus", "accident", "accede", "succeed", "bacci", "mac caffrey", "mac gregor",
          "edge", "edgar", "ghislane", "ghiradelli", "hugh", "bough", "broughton", "laugh", "mclaughlin", "cough", "gough", "rough",
          "cagney", "tagliaro", "danger", "ranger", "manger", "biaggi", "rogier", "hochmeier", "island", "isle", "carlisle", "carlysle",
          "sugar", "schmidt", "smith", "snider", "schneider", "school", "schooner", "schermerhorn", "schenker", "resnais", "artois",
          "thomas", "thames", "wasserman", "vasserman", "uomo", "womo", "arnow", "arnoff", "filipowicz", "breaux", "zhao", "jose",
          "san jacinto", "cabrillo", "gallegos", "bajador", "yankelovich", "jankelowicz", "dumb", "thumb", "campbell", "raspberry",
          "van chu", "von gogh", "sch", "gnome", "knight", "pneu", "wright", "psych", "xavier", "x", "xx", "", "a", "h", "wh", "w",
          "çelik", "ñandú", "Ç", "Ñ", "ǆ", "рус", "щ", "ß", "æsir", "ã", "Ça", "Ño", "ӂ", "a" * 40, "x" * 40, "th" * 20]
for w in extra:
    words[w] = None
metaphone = [[w, *doublemetaphone(w)] for w in words]

json.dump({"probablepeople": "0.5.6", "python_crfsuite": "0.9.12", "doublemetaphone": "1.2", "cases": out, "metaphone": metaphone},
          open("test/reference.json", "w"), ensure_ascii=False)
errors = sum("error" in r[t]["tag"] for r in out for t in TYPES)
print(len(out), "names,", sum(len(r["tokens"]) for r in out), "tokens,", errors, "repeated-label errors (all models),",
      sum("attrs" in r for r in out), "with attributes,", len(metaphone), "metaphone words")
