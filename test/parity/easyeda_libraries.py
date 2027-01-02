#!/usr/bin/env python3
"""Makes libraries of EasyEDA's standard edition for foreign_library_diff.py: easyeda_libraries.py FOLDER [COPIES] [SEED]

Boards, footprints, sheets and symbols with some of the parts of KiCad's own test files, as they are and with fields changed,
taken out or repeated, each alone or in an archive. KICAD_REF is KiCad's source."""
import glob, json, os, random, re, sys, zipfile

OUT, N, SEED = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 200, int(sys.argv[3]) if len(sys.argv) > 3 else 1
REF = os.environ.get("KICAD_REF", os.path.dirname(os.path.abspath(__file__)) + "/../../.ref/Backplane_KiCad")
os.makedirs(OUT)
prints, looks, others, drawn = [], [], [], []
for f in sorted(glob.glob(REF + "/qa/data/**/easyeda/*.json", recursive=True)):
    d = json.load(open(f, encoding="utf-8"))
    if "schematics" in d:
        for s in d["schematics"]:
            for x in s["dataStr"]["shape"]: (looks if x.startswith("LIB") else drawn).append(x)
    elif "shape" in d:
        for x in d["shape"]: (prints if x.startswith("LIB") else others).append(x)
if not prints or not looks: sys.exit("no files of EasyEDA under " + REF)
R = random.Random(SEED)
ODD = ["", "0", "-1", "1", "2", "11", "90", "45", "180", "270", "359.5", "33.3", "1e3", "-0.25", "none", "nan", "inf", "1x", "x", " 5", "5 ", "1,5", "Y", "N", "show", "100000", "-300000", "845000", "1e9", "1e300", "-inf", "0.0001", "é", "a:b/c", "${REFERENCE}", "&lt;b&gt;", "NONE"]
LAYERS = ["1", "2", "3", "4", "5", "6", "7", "8", "10", "11", "12", "13", "14", "15", "19", "21", "22", "99", "100", "101", "Hole", "0", ""]


def pick(rows, most):
    """Short ones more often, as a large part takes long and has little more to tell."""
    short = [x for x in rows if len(x) < 6000]
    return [R.choice(rows if R.random() < 0.1 else short) for _ in range(R.randint(1, most))]


def odd(text, times):
    """One thing of a file with some fields changed."""
    for _ in range(times):
        lines = text.split("#@$")
        i = R.randrange(len(lines))
        sep = R.choice(["~", "~", "~", "`", "^^", " "])
        w = lines[i].split(sep)
        k, how = R.randrange(len(w)), R.random()
        if how < 0.45: w[k] = R.choice(ODD)
        elif how < 0.6: w[k] = R.choice(LAYERS)
        elif how < 0.72: w[k] = re.sub(r"\d", lambda m: str(R.randrange(10)), w[k], count=2)
        elif how < 0.8: del w[k:]
        elif how < 0.86: del w[k]
        elif how < 0.92: w.insert(k, w[k])
        else: lines.insert(i, lines[i])
        lines[i if how < 0.92 else i + 1] = sep.join(w) if how < 0.92 else lines[i]
        text = "#@$".join(lines)
    return text


def turned(x):
    """A part at another angle or on the other side."""
    lines = x.split("#@$")
    w = lines[0].split("~")
    w += [""] * (9 - len(w))
    if R.random() < 0.6: w[4] = R.choice(["0", "90", "180", "270", "45", "30", "-90", "12.5", "360", "450"])
    if R.random() < 0.4: w[7] = R.choice(["1", "2", "2", "3", "0", "2.9"])
    return "#@$".join(["~".join(w)] + lines[1:])


def params(x):
    w = x.split("#@$")[0].split("~")[3].split("`")
    return {w[i]: w[i + 1] for i in range(0, len(w) - 1, 2)}


def document(kind):
    """A document with what KiCad needs, and now and then something other than that."""
    times = R.choice([0, 0, 0, 1, 1, 2, 4])
    far = {"x": R.choice([0, "0", 400, "4000", "300.5"]), "y": R.choice([0, "0", 300, "3000", "-20.25"])}
    head = {"docType": str(kind), "editorVersion": "6.5.34", **far}
    d = {"head": head, "canvas": "CA~1000~1000~#FFFFFF~yes~#CCCCCC~5~1000~1000~line~0.5~pixel~5~0~0"}
    if kind in (3, 14):
        d["shape"] = [odd(turned(x), times) for x in pick(prints, 4)] + [odd(x, times) for x in R.sample(others, 2)]
        if R.random() < 0.3: d["shape"].append(d["shape"][0])
        d["layers"] = ["1~TopLayer~#FF0000~true~true~true~", "2~BottomLayer~#0000FF~true~false~true~"]
    elif kind == 4:
        x = pick(prints, 1)[0]
        w = x.split("#@$")
        at = w[0].split("~")
        head["x"], head["y"] = at[1], at[2]
        d["shape"] = [odd(y, times and R.random() < 0.2) for y in w[1:]]
        d["layers"] = []
        where = R.random()
        if where < 0.5: head["c_para"] = params(x)
        elif where < 0.9: d["c_para"] = params(x)
        if R.random() < 0.15: d.get("c_para", head.get("c_para", {})).pop("package", None)
    elif kind == 2:
        x = pick(looks, 1)[0]
        w = x.split("#@$")
        at = w[0].split("~")
        head["x"], head["y"] = at[1], at[2]
        d["shape"] = [odd(y, times and R.random() < 0.2) for y in w[1:]]
        if R.random() < 0.9: (head if R.random() < 0.5 else d)["c_para"] = params(x)
    else:
        sheet = lambda: [odd(x, times) for x in pick(looks, 5)] + R.sample(drawn, 2)
        d["shape"] = sheet()
        if R.random() < 0.3: d["shape"].append(d["shape"][0])
        if kind == 5:
            one = lambda s: {"docType": R.choice(["1", "1", 1]), "title": "S", "dataStr": R.choice([dict, json.dumps])({"head": {"docType": "1"}, "shape": s})}
            d = {"docType": "5", "title": "T", "schematics": [one(sheet()) for _ in range(R.randint(1, 3))]}
            if R.random() < 0.3: R.choice(d["schematics"])[R.choice(["title", "dataStr", "docType", "head", "canvas"])] = R.choice([5, "x", [], {}, ["a"], {"shape": 5}, {"shape": ["LIB", 5]}, {"canvas": 1, "shape": []}])
            if R.random() < 0.1: d["schematics"].insert(0, R.choice([5, "x", [], {}, {"docType": 1, "dataStr": "[1]"}]))
    if times:
        for _ in range(R.choice([0, 0, 1])):
            k = R.choice(["canvas", "title", "c_para", "layers", "uuid", "schematics", "head", "shape", "docType"])
            d[k] = R.choice([None, 5, "x", [], {}, ["a"], {"a": "b"}, True])
    return d


for i in range(N):
    kind = R.choice([3, 3, 3, 14, 4, 4, 1, 1, 1, 5, 5, 2, 2])
    d = document(kind)
    if R.random() < 0.1: d = {"success": True, "dataStr": d}
    text = json.dumps(d, ensure_ascii=R.random() < 0.5)
    if R.random() < 0.03: text = text[:R.randrange(len(text))]
    name = f"k{kind}_{i:04}"
    if R.random() < 0.15:
        with zipfile.ZipFile(f"{OUT}/{name}{R.choice(['.zip', '.zip', '.ZIP'])}", "w", zipfile.ZIP_DEFLATED) as z: z.writestr("a/one.json", text)
    else:
        open(f"{OUT}/{name}{R.choice(['.json'] * 9 + ['.JSON'])}", "w", encoding="utf-8").write(text)
