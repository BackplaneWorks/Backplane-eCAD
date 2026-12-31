#!/usr/bin/env python3
"""`sch import` of pictures in TARGET 3001!, gEDA and binary PADS schematics, ours against KiCad's.

    sch_more_pictures.py path/to/kicad_cli OLE_IMAGES.sch

Makes small files with one picture of every kind that KiCad reads, some cut off and some in a text that is not right. JPEGs
that are not stretched, which KiCad writes again, are of many sizes. In gEDA sheets they stand in the sheet or beside it.
OLE_IMAGES.sch is KiCad's qa/data/eeschema/plugins/pads/binary/ole_images.sch. KEEP a folder to keep the files in.
OrCAD designs have theirs in sch_orcad_designs.py with KINDS=1 ONLY=picture.
"""
import base64, importlib.util, io, os, random, struct, sys, tempfile
from pathlib import Path

from PIL import Image

import sch_import_diff as diff

HERE = Path(__file__).resolve().parent


def pictures():
    os.environ.setdefault("KICAD_CLI", "kicad-cli")
    keep, sys.argv = sys.argv, [sys.argv[0], sys.argv[1]]
    sys.path.insert(0, str(HERE))
    import pictures_diff
    sys.argv = keep
    every = pictures_diff.pictures()
    out = {n: every[n] for n in ("gif", "gif-clear", "gif-laced", "tiff-tiff_lzw", "pcx", "ppm", "tga-24", "xpm", "ico", "cur", "ani", "bmp-24")}
    rng = random.Random(3)

    def jpeg(w, h, mode="RGB", **more):
        b = io.BytesIO()
        k = 3 if mode == "RGB" else 1
        pixels = bytes(rng.randrange(256) if rng.random() < .3 else (i * 3 + i // w) & 255 for i in range(w * h * k))
        Image.frombytes(mode, (w, h), pixels).save(b, "JPEG", **more)
        return b.getvalue()

    for w, h in ((1, 1), (8, 8), (16, 16), (17, 9), (40, 24), (33, 47), (120, 81)):
        out[f"jpeg-{w}x{h}"] = jpeg(w, h, quality=rng.choice([40, 75, 95]))
    out["jpeg-dpi"] = jpeg(30, 20, dpi=(144, 144))
    out["jpeg-grey"] = jpeg(30, 20, "L")
    cm = bytearray(jpeg(30, 20, dpi=(144, 144)))
    cm[13:18] = bytes([2, 0, 59, 0, 59])
    out["jpeg-cm"] = bytes(cm)
    png = io.BytesIO()
    Image.frombytes("RGB", (9, 6), rng.randbytes(162)).save(png, "PNG", dpi=(150, 150))
    png = png.getvalue()
    out.update({"png": png, "png-cut": png[:-30], "png-hurt": png[:70] + b"x" + png[71:], "words": b"no picture at all", "cut-bmp": every["bmp-24"][:70], "cut-gif": every["gif"][:20]})
    return out


def size(d):
    try:
        return Image.open(io.BytesIO(d)).size
    except Exception:
        return 10, 10


def target(d, stretch, turn, text=None):
    """The smallest project with a rectangle that has a picture in it."""
    i32 = lambda v: struct.pack("<i", v)
    word = lambda s: i32(len(s)) + s
    w, h = size(d)
    step = 10000000 // max(w, h)
    box = (w * step * (2 if stretch else 1), h * step)
    base = struct.pack("<HHii4B", 0, 0, 20000000, 30000000, 0, 0, 101, 5)
    code = text if text is not None else base64.b64encode(d).replace(b"+", b"_")
    rect = bytes([5]) + base + i32(2) + word(b"JPEG_PICTURE") + word(code) + i32(box[1]) + i32(box[0]) + struct.pack("<f", turn)
    out = i32(0x2320) + word(b"TARGET") * 3 + bytes(70 + 94 + 100 + 100 + 119 + 1) + bytes([16]) + i32(0) + bytes([16]) + i32(0) + bytes([16]) + i32(1) + rect + bytes([255])
    out += bytes(254) + i32(0) * 2 + bytes(30) + word(b"") + bytes(2) + i32(0) * 4 + bytes(321) + word(b"") * 16 + bytes(1) + word(b"") * 2 + bytes(37)
    return out + word(b"") + word(b"test") + i32(0) + bytes(1) + word(b"Main") + word(b"") * 131 + bytes(1)


def geda(rows):
    return "v 20130925 2\n" + "".join(rows) + "L 40100 40100 41000 41000 3 0 0 0 -1 -1\n"


def main():
    with tempfile.TemporaryDirectory() as folder:
        out = Path(os.environ.get("KEEP", folder))
        out.mkdir(parents=True, exist_ok=True)
        files = []

        def put(name, data):
            (out / name).write_bytes(data if isinstance(data, bytes) else data.encode())
            files.append(str(out / name))

        of = importlib.util.spec_from_file_location("picture_cases", HERE / "sch_pads_picture_cases.py")
        pads = importlib.util.module_from_spec(of)
        of.loader.exec_module(pads)
        source = Path(sys.argv[2]).read_bytes()
        where = pads.sectors(source[pads.AT:pads.AT + pads.LONG])
        every = pictures()
        for n, d in every.items():
            for i, (stretch, turn) in enumerate([(False, 0), (True, 0), (False, 90)]):
                put(f"target_{n}_{i}.T3001", target(d, stretch, turn))
            code = base64.encodebytes(d).decode()
            (out / f"{n}.pic").write_bytes(d)
            place = [f"G {40200 + 900 * i} {40300 + 700 * i} 800 500 {turn} {over} " for i, (turn, over) in enumerate([(0, 0), (90, 0), (0, 1), (270, 1)])]
            put(f"geda_in_{n}.sch", geda([f"{p}1\n{n}.pic\n{code}.\n" for p in place]))
            put(f"geda_beside_{n}.sch", geda([f"{p}0\n{n}.pic\n" for p in place]))
            for i, (over, down) in enumerate([(0, 0), (1, 0), (0, 1)]):
                b = bytearray(source)
                for k, v in enumerate(struct.pack("<I", len(d)) + d):
                    b[pads.AT + where[k]] = v
                left, low, right, top = struct.unpack_from("<4i", source, pads.END + 16)
                right, top = left + 800, low + 500
                if over:
                    left, right = right, left
                if down:
                    low, top = top, low
                struct.pack_into("<8i", b, pads.END, 30, 30, 230, 130, left, low, right, top)
                put(f"pads_{n}_{i}.sch", bytes(b))
        png = base64.b64encode(every["png"])
        for n, code in {"open": png.rstrip(b"="), "more": png + b"=", "odd": png[:41] + b"!" + png[41:], "blank": png[:40] + b" " + png[40:], "short": png[:41], "none": b""}.items():
            put(f"target_text_{n}.T3001", target(every["png"], False, 0, code.replace(b"+", b"_")))
            put(f"geda_text_{n}.sch", geda([f"G 40200 40300 800 500 0 0 1\nx.png\n{code.decode()}\n.\n"]))
        put("geda_missing.sch", geda(["G 40200 40300 800 500 0 0 0\nnothing.png\n"]))
        sys.argv[2:] = sorted(files) + ["--format", "auto"]
        return diff.main()


if __name__ == "__main__":
    sys.exit(main())
