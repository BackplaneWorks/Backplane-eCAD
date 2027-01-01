"""Schematics with words and lists lost, doubled or changed: csamut.py OUT COUNT SEED FILE..."""
import random, re, sys
from pathlib import Path
out, count, seed, files = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]), sys.argv[4:]
r = random.Random(seed); texts = [Path(f).read_bytes().decode("latin1") for f in files]
for i in range(count):
    s = r.choice(texts)
    for _ in range(r.choice([1, 1, 2, 3])):
        kind = r.random(); found = list(re.finditer(r'(?<=[ (])"?[^\s()"]+"?(?=[ )\n])' if kind < .6 else r"\([A-Z]", s))
        if not found: break
        m = r.choice(found)
        if kind < .6: s = s[:m.start()] + r.choice(["", "", "0", "-1", "-7", "1", "77", "abc", '""', str(r.randrange(10 ** 6)), "99999999999999999999", r.choice(re.findall(r"[A-Z]+\d*", s))]) + s[m.end():]; continue
        deep, e = 0, m.start()
        while True:
            deep += (s[e] == "(") - (s[e] == ")"); e += 1
            if deep == 0 or e == len(s): break
        s = s[:m.start()] + (s[m.start():e] * 2 if kind < .75 else "") + s[e:]
    (out / f"changed-{seed}-{i}.csa").write_bytes(s.encode("latin1"))
