#!/usr/bin/env python3
"""Pictures on a sheet against live KiCad: which kinds open, and what a plot shows of each.

usage: pictures_diff.py CLI [NAME...]

Makes small pictures of every kind that KiCad's loader takes (PNG in all its forms, JPEG, BMP, GIF, TIFF and others) and
damaged ones, places each on a sheet, and compares the exit code and the SVG of `sch export svg`. Needs Pillow. The
bridge is off. KICAD_CLI names KiCad's program.
"""
import base64, io, os, random, re, struct, subprocess, sys, tempfile, tarfile, zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from PIL import Image

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
CLI = os.path.abspath(sys.argv[1])

def saved(im, kind, **how):
    out = io.BytesIO(); im.save(out, kind, **how); return out.getvalue()

def chunk(kind, data): return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

def png(w, h, depth, color, lace=0, extra=b"", seed=1):
    """A PNG with random samples: any depth, kind of colour and interlacing."""
    r = random.Random(seed); many = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color]
    top = (1 << depth) - 1 if color != 3 else min((1 << depth) - 1, 15)
    px = [[[r.randint(0, top) for _ in range(many)] for _ in range(w)] for _ in range(h)]
    def rows(xs, ys):
        if not xs or not ys: return b""
        out = b""
        for y in ys:
            bits = "".join(format(v, f"0{depth}b") for x in xs for v in px[y][x])
            bits += "0" * (-len(bits) % 8)
            out += b"\0" + int(bits, 2).to_bytes(len(bits) // 8, "big")
        return out
    if lace:
        raw = b"".join(rows(list(range(x0, w, dx)), list(range(y0, h, dy))) for x0, y0, dx, dy in ((0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)))
    else: raw = rows(list(range(w)), list(range(h)))
    colors = chunk(b"PLTE", bytes((i * 37 + c * 80) % 256 for i in range(16) for c in range(3))) if color == 3 else b""
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, depth, color, 0, 0, lace)) + colors + extra + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")

def pictures():
    r = random.Random(4); w, h = 13, 9
    full = Image.new("RGB", (w, h)); full.putdata([(x * 19 % 256, y * 28 % 256, (x * y * 7) % 256) for y in range(h) for x in range(w)])
    clear = full.convert("RGBA"); clear.putalpha(Image.frombytes("L", (w, h), bytes(r.choice([0, 80, 128, 255]) for _ in range(w * h))))
    grey, bits, list_ = full.convert("L"), full.convert("1"), full.convert("P", palette=Image.ADAPTIVE, colors=9)
    out = {}
    for color, depths in ((0, (1, 2, 4, 8, 16)), (2, (8, 16)), (3, (1, 2, 4, 8)), (4, (8, 16)), (6, (8, 16))):
        for depth in depths:
            for lace in (0, 1): out[f"png-{color}-{depth}{'-laced' if lace else ''}"] = png(w, h, depth, color, lace)
    out["png-grey-key"] = png(w, h, 4, 0, 0, chunk(b"tRNS", struct.pack(">H", 5)))
    out["png-rgb-key"] = png(w, h, 8, 2, 0, chunk(b"tRNS", struct.pack(">HHH", *png(w, h, 8, 2)[100:103])))
    out["png-list-clear"] = png(w, h, 4, 3, 0, chunk(b"tRNS", bytes([0, 128, 255, 10])))
    out["png-list-hole"] = png(w, h, 4, 3, 0, chunk(b"tRNS", bytes([255, 0])))
    out["png-list-short"] = png(w, h, 8, 3).replace(chunk(b"PLTE", bytes((i * 37 + c * 80) % 256 for i in range(16) for c in range(3))), chunk(b"PLTE", bytes(range(9))))
    out["png-gamma"] = png(w, h, 8, 2, 0, chunk(b"gAMA", struct.pack(">I", 100000)))
    out["png-dots"] = png(w, h, 8, 2, 0, chunk(b"pHYs", struct.pack(">IIB", 5000, 5000, 1)))
    out["png-dots-odd"] = png(w, h, 8, 2, 0, chunk(b"pHYs", struct.pack(">IIB", 3780, 7000, 1)))
    out["png-dots-none"] = png(w, h, 8, 2, 0, chunk(b"pHYs", struct.pack(">IIB", 72, 72, 0)))
    good = png(w, h, 8, 2)
    out["png-tail"] = good + b"more after the end"
    out["bad-crc-head"] = good[:29] + bytes([good[29] ^ 1]) + good[30:]
    out["bad-crc-side"] = png(w, h, 8, 2, 0, chunk(b"tEXt", b"a\0b")[:-1] + b"?")
    out["bad-cut"] = good[:-30]
    out["bad-no-end"] = good[:-12]
    out["bad-data"] = good[:60] + bytes([good[60] ^ 255]) + good[61:]
    out["bad-words"] = b"this is no picture at all, only words"
    out["bad-empty"] = b""
    for q in (30, 95): out[f"jpeg-{q}"] = saved(full, "JPEG", quality=q)
    out["jpeg-grey"] = saved(grey, "JPEG"); out["jpeg-steps"] = saved(full, "JPEG", progressive=True)
    out["jpeg-dots"] = saved(full, "JPEG", dpi=(150, 150)); out["jpeg-cut"] = saved(full, "JPEG")[:-40]
    out["jpeg-cmyk"] = saved(full.convert("CMYK"), "JPEG")
    out["bmp-24"] = saved(full, "BMP"); out["bmp-8"] = saved(list_, "BMP"); out["bmp-1"] = saved(bits, "BMP"); out["bmp-grey"] = saved(grey, "BMP")
    out["bmp-32"] = saved(clear, "BMP"); out["bmp-dots"] = saved(full, "BMP", dpi=(150, 150)); out["bmp-cut"] = out["bmp-24"][:-40]
    pal = b"".join(bytes([i * 16, 255 - i * 16, i * 7, 0]) for i in range(16))
    four = b"".join((bytes((r.randrange(256)) for _ in range((w + 1) // 2)) + b"\0\0\0\0")[:8] for _ in range(h))
    def bmp(bits_, how, colors, data, tall=h): return b"BM" + struct.pack("<IHHI", 54 + len(colors) + len(data), 0, 0, 54 + len(colors)) + struct.pack("<IiiHHIIiiII", 40, w, tall, 1, bits_, how, len(data), 2835, 2835, len(colors) // 4 if how != 3 else 0, 0) + colors + data
    out["bmp-4"] = bmp(4, 0, pal, four)
    out["bmp-down"] = bmp(4, 0, pal, four, -h)
    out["bmp-rle8"] = bmp(8, 1, pal, b"".join(bytes([5, y, 0, 3, 1, 2, 3, 0, w - 8, 9]) + b"\0\0" for y in range(h)) + b"\0\1")
    out["bmp-rle4"] = bmp(4, 2, pal, b"".join(bytes([w, y * 16 + 3]) + b"\0\0" for y in range(h)) + b"\0\1")
    out["bmp-16"] = bmp(16, 0, b"", b"".join((bytes(r.randrange(256) for _ in range(w * 2)) + b"\0\0")[:28] for _ in range(h)))
    out["bmp-565"] = bmp(16, 3, struct.pack("<III", 0xF800, 0x7E0, 0x1F), b"".join((bytes(r.randrange(256) for _ in range(w * 2)) + b"\0\0")[:28] for _ in range(h)))
    out["gif"] = saved(list_, "GIF"); out["gif-grey"] = saved(grey, "GIF"); out["gif-laced"] = saved(list_, "GIF", interlace=1); out["gif-plain"] = saved(list_, "GIF", interlace=0)
    out["gif-clear"] = saved(list_, "GIF", transparency=2); out["gif-moves"] = saved(list_, "GIF", save_all=True, append_images=[list_.rotate(180)], duration=100)
    big = Image.new("P", (90, 70)); big.putpalette(bytes(r.randrange(256) for _ in range(768))); big.putdata([r.randrange(256) for _ in range(6300)])
    out["gif-big"] = saved(big, "GIF"); out["gif-cut"] = out["gif-big"][:-900]
    for how in ("raw", "tiff_lzw", "packbits", "tiff_deflate", "jpeg"): out[f"tiff-{how}"] = saved(full, "TIFF", compression=how)
    out["tiff-clear"] = saved(clear, "TIFF"); out["tiff-grey"] = saved(grey, "TIFF"); out["tiff-list"] = saved(list_, "TIFF"); out["tiff-bits"] = saved(bits, "TIFF")
    out["tiff-group4"] = saved(bits, "TIFF", compression="group4"); out["tiff-group3"] = saved(bits, "TIFF", compression="group3"); out["tiff-dots"] = saved(full, "TIFF", dpi=(150, 150))
    out["tiff-big-end"] = tiff_other_end(full)
    out["ico"] = saved(clear.resize((16, 16)), "ICO", sizes=[(16, 16)], bitmap_format="bmp"); out["ico-png"] = saved(clear.resize((16, 16)), "ICO", sizes=[(16, 16)])
    out["pcx"] = saved(full, "PCX"); out["pcx-list"] = saved(list_, "PCX")
    out["ppm"] = saved(full, "PPM"); out["pgm"] = saved(grey, "PPM"); out["pbm"] = saved(bits, "PPM")
    out["ppm-words"] = f"P3\n{w} {h}\n255\n".encode() + " ".join(str(v) for v in full.tobytes()).encode() + b"\n"
    out["tga"] = saved(full, "TGA"); out["tga-rle"] = saved(clear, "TGA", compression="tga_rle"); out["tga-list"] = saved(list_, "TGA")
    out["xpm"] = b'/* XPM */\nstatic const char *a[] = {\n"3 2 2 1",\n"a c #FF0000",\n"b c None",\n"aba",\n"bab"\n};\n'
    for name, extra in {"tiled": (64, 48, True, 1), "planes": (13, 9, False, 2), "tiled-planes": (64, 48, True, 2)}.items(): out[f"tiff-{name}"] = tiff(*extra)
    for way in range(2, 9): out[f"tiff-way-{way}"] = tiff(13, 9, False, 1, more=[(274, way)])
    for bits_ in (1, 2, 4, 8, 16):
        for kind in (0, 1, 3):
            if (bits_, kind) != (16, 3): out[f"tiff-{bits_}-{kind}"] = tiff(13, 9, False, 1, bits=bits_, kind=kind, each=1)
    out["tiff-16"] = tiff(13, 9, False, 1, bits=16); out["tiff-16-lzw"] = tiff(13, 9, False, 1, bits=16, pack=8, more=[(317, 2)])
    for see in (0, 1, 2):
        out[f"tiff-see-{see}"] = tiff(13, 9, False, 1, each=4, more=[(338, see)]); out[f"tiff-grey-see-{see}"] = tiff(13, 9, False, 1, each=2, kind=1, more=[(338, see)])
        out[f"tiff-16-see-{see}"] = tiff(13, 9, False, 1, each=4, bits=16, more=[(338, see)]); out[f"tiff-planes-see-{see}"] = tiff(13, 9, False, 2, each=4, more=[(338, see)])
        out[f"tiff-1-see-{see}"] = tiff(13, 9, False, 1, each=2, kind=1, bits=1, more=[(338, see)])
    out["tiff-four"] = tiff(13, 9, False, 1, each=4); out["tiff-inks"] = tiff(13, 9, False, 1, each=4, kind=5); out["tiff-inks-planes"] = tiff(13, 9, False, 2, each=4, kind=5)
    for a, b in ((1, 1), (2, 1), (2, 2), (4, 1), (4, 2), (4, 4), (1, 2)): out[f"tiff-hues-{a}{b}"] = tiff(13, 9, False, 1, kind=6, hue=(a, b), more=[(530, (a, b))])
    out["tiff-predict"] = tiff(13, 9, False, 1, pack=8, more=[(317, 2)]); out["tiff-strips"] = tiff(13, 30, False, 1, rows=7); out["tiff-short"] = tiff(13, 30, False, 1, rows=7)[:-900]
    out["tiff-cm"] = tiff(13, 9, False, 1, dots=(60.5, 3)); out["tiff-no-unit"] = tiff(13, 9, False, 1, dots=(72, 1))
    wide = Image.new("1", (300, 40)); wide.putdata([255 if (x // 7 * y) % 5 < 2 or x > 200 else 0 for y in range(40) for x in range(300)])
    for how in ("group3", "group4", "tiff_ccitt"): out[f"tiff-wide-{how}"] = saved(wide, "TIFF", compression=how)
    out["tiff-group3-2"] = saved(wide, "TIFF", compression="group3", tiffinfo={292: 1}); out["tiff-order"] = saved(wide, "TIFF", compression="group4", tiffinfo={266: 2})
    noise = Image.frombytes("RGB", (90, 70), bytes(r.randrange(256) for _ in range(90 * 70 * 3)))
    out["tiff-lzw-big"] = saved(noise, "TIFF", compression="tiff_lzw"); out["tiff-jpeg-big"] = saved(full.resize((90, 70)), "TIFF", compression="jpeg", quality=60)
    out["tiff-jpeg-inks"] = saved(full.resize((40, 30)).convert("CMYK"), "TIFF", compression="jpeg"); out["tiff-jpeg-grey"] = saved(grey.resize((40, 30)), "TIFF", compression="jpeg")
    out["bmp-old"] = b"BM" + struct.pack("<IHHI", 26 + 48 + 72, 0, 0, 26 + 48) + struct.pack("<IHHHH", 12, w, h, 1, 4) + bytes(r.randrange(256) for _ in range(48)) + four
    out["bmp-shift"] = b"BM" + struct.pack("<IHHI", 54 + 64 + 72 + 10, 0, 0, 54 + 64 + 10) + bmp(4, 0, pal, four)[14:118] + b"x" * 10 + four
    out["bmp-few"] = bmp(8, 0, pal, bytes(i % 16 for i in range(16 * h))); out["bmp-skip"] = bmp(8, 1, pal, bytes([0, 2, 3, 2, 4, 5, 0, 0, 0, 1])); out["bmp-far-cut"] = saved(noise, "BMP")[:-3000]
    size16 = clear.resize((16, 16)); many = [clear.resize((n, n)) for n in (32, 48)]
    for depth in (1, 4, 8, 24): out[f"ico-{depth}"] = icon(16, depth, 1)
    out["ico-many"] = saved(many[1], "ICO", sizes=[(16, 16), (32, 32), (48, 48)], bitmap_format="bmp"); out["cur"] = icon(16, 24, 2)
    part = lambda name, data: name + struct.pack("<I", len(data)) + data + b"\0" * (len(data) % 2)
    for name, seq in {"ani": b"", "ani-order": part(b"seq ", struct.pack("<II", 1, 0))}.items():
        inner = b"ACON" + part(b"anih", struct.pack("<9I", 36, 2, 2, 0, 0, 0, 0, 10, 1)) + seq + part(b"LIST", b"fram" + part(b"icon", icon(16, 24, 2)) + part(b"icon", icon(16, 8, 2)))
        out[name] = b"RIFF" + struct.pack("<I", len(inner)) + inner
    big_ = lambda name, data: name + struct.pack(">I", len(data)) + data + b"\0" * (len(data) % 2)
    for name, planes, mode, colors in (("iff", 4, None, 16), ("iff-24", 24, None, 0), ("iff-ham", 6, 0x800, 16), ("iff-half", 6, 0x80, 32), ("iff-ham8", 8, 0x800, 64), ("iff-8", 8, None, 256)):
        body = big_(b"BMHD", struct.pack(">HHHHBBBBHBBHH", w, h, 0, 0, planes, 0, 0, 0, 3, 1, 1, w, h)) + (big_(b"CMAP", bytes(r.randrange(256) for _ in range(colors * 3))) if colors else b"") + (big_(b"CAMG", struct.pack(">I", mode)) if mode else b"")
        body += big_(b"BODY", bytes(r.randrange(256) for _ in range(2 * h * planes)))
        out[name] = b"FORM" + struct.pack(">I", len(body) + 4) + b"ILBM" + body
    row = bytes(range(8)); runs = b"".join(bytes([1, 9, 8]) if i % 2 else bytes([255, 170]) for i in range(h * 4))
    out["iff-runs"] = b"FORM\0\0\0\0ILBM" + big_(b"BMHD", struct.pack(">HHHHBBBBHBBHH", w, h, 0, 0, 4, 0, 1, 0, 0, 1, 1, w, h)) + big_(b"CMAP", bytes(i * 5 for i in range(48))) + big_(b"BODY", runs)
    out["xpm-names"] = b'/* XPM */\nstatic char *a[] = {\n/* size */\n"4 2 4 2 0 0",\n"aa c Dark Green",\n"bb m black c grey50",\n"cc c #12F",\n"dd c none",\n"aabbccdd",\n"ddccbbaa"\n};\n'
    out["xpm-long"] = out["xpm-names"].replace(b"#12F", b"#123456789ABC"); out["xpm-short"] = out["xpm-long"].replace(b'"ddccbbaa"', b'"ddccbb"')
    out["jpeg-inks-plain"] = saved(full.resize((40, 30)).convert("CMYK"), "JPEG", quality=70)
    for a in range(3): out[f"jpeg-hues-{a}"] = saved(noise, "JPEG", quality=80, subsampling=a)
    out["jpeg-cut-far"] = saved(noise, "JPEG", quality=80)[:-3000]; out["jpeg-cut-steps"] = saved(noise, "JPEG", quality=80, progressive=True)[:-3000]
    # Of those that come in steps, libjpeg guesses what is missing from the blocks around, in another way for each step.
    soft = Image.linear_gradient("L").resize((90, 70)); soft = Image.merge("RGB", (soft, soft.transpose(Image.Transpose.ROTATE_180), soft.transpose(Image.Transpose.FLIP_LEFT_RIGHT)))
    for name, picture in {"soft": soft, "steps": noise, "narrow": noise.crop((0, 0, 9, 70)), "flat": noise.crop((0, 0, 90, 7)), "grey": noise.convert("L")}.items():
        for sub in (0, 1, 2):
            whole = saved(picture, "JPEG", quality=60, progressive=True, **({} if name == "grey" else {"subsampling": sub}))
            for part_ in (3, 5, 7, 9): out[f"jpeg-{name}-{sub}-{part_}"] = whole[:len(whole) * part_ // 10]
    for n in range(1, 17): out[f"ani-{n}"] = out["ani"] + b"\0" * n
    out["jpeg-restart"] = saved(noise, "JPEG", quality=80, restart_marker_rows=1); out["jpeg-cm"] = with_dots(saved(full, "JPEG"), 2, 60); out["jpeg-no-unit"] = with_dots(saved(full, "JPEG"), 0, 150)
    out["pgm-16"] = b"P5\n13 9\n4095\n" + bytes(r.randrange(256) for _ in range(234)); out["ppm-note"] = b"P6\n# a remark\n13 9\n255\n" + full.tobytes(); out["pgm-words"] = b"P2\n3 2\n15\n0 3 6\n9 12 15\n"
    out["pcx-cut"] = out["pcx"][:-200]; out["ppm-cut"] = out["ppm"][:-100]; out["tga-cut"] = out["tga"][:-100]
    for bits_ in (16, 24, 32): out[f"tga-{bits_}"] = tga(2, bits_, r); out[f"tga-down-{bits_}"] = tga(2, bits_, r, 32)
    out["tga-grey"] = saved(grey, "TGA"); out["tga-grey-see"] = saved(grey.convert("LA"), "TGA")
    # Made with KiCad's own libtiff and with jpegtran: the rarer ways to pack a TIFF, and JPEG with arithmetic coding.
    with tarfile.open(Path(__file__).with_name("rare_pictures.tar.xz")) as rare: out.update({f"rare-{Path(m.name).stem}": rare.extractfile(m).read() for m in rare})
    out["webp"] = saved(full, "WEBP", lossless=True); out["webp-lossy"] = saved(full, "WEBP")
    out["webp-clear"] = saved(clear, "WEBP"); out["webp-clear-lossless"] = saved(clear, "WEBP", lossless=True, exact=True)
    out["webp-moves"] = saved(full, "WEBP", save_all=True, append_images=[full.rotate(180)], duration=90)
    return out

def tiff_other_end(im):
    w, h = im.size; data = im.tobytes()
    tags = [(256, 3, 1, w << 16), (257, 3, 1, h << 16), (258, 3, 3, 8 + 2 + 10 * 12 + 4), (259, 3, 1, 1 << 16), (262, 3, 1, 2 << 16), (273, 4, 1, 8 + 2 + 124 + 6), (277, 3, 1, 3 << 16), (278, 3, 1, h << 16), (279, 4, 1, len(data)), (284, 3, 1, 1 << 16)]
    return b"MM\0*" + struct.pack(">I", 8) + struct.pack(">H", 10) + b"".join(struct.pack(">HHII", *t) for t in tags) + struct.pack(">I", 0) + struct.pack(">HHH", 8, 8, 8) + data

def tiff(w, h, tiled, planar, bits=8, each=3, kind=2, pack=1, rows=None, dots=None, hue=None, more=()):
    """A TIFF with random samples, in strips or in tiles of 32 by 16."""
    r = random.Random(w * h + bits + each); count = each if planar == 2 else 1; one = 1 if planar == 2 else each
    parts = []
    tw, th = (32, 16) if tiled else (w, rows or h)
    for _ in range(count):
        for y in range(0, h, th):
            for _x in range(0, w, tw):
                high = th if tiled else min(th, h - y)
                size = -(-tw // hue[0]) * -(-high // hue[1]) * (hue[0] * hue[1] + 2) if hue else (tw * one * bits + 7) // 8 * high
                data = bytes(r.randrange(256) for _ in range(size))
                parts.append(zlib.compress(data) if pack == 8 else data)
    tags = {256: (3, [w]), 257: (3, [h]), 258: (3, [bits] * each), 259: (3, [pack]), 262: (3, [kind]), 277: (3, [each]), 284: (3, [planar])}
    tags.update({322: (3, [tw]), 323: (3, [th])} if tiled else {278: (3, [th])})
    if kind == 3: tags[320] = (3, [r.randrange(65536) for _ in range(3 << bits)])
    if dots: tags[282] = tags[283] = (5, [int(dots[0] * 100), 100]); tags[296] = (3, [dots[1]])
    for k, v in more: tags[k] = (3, list(v) if isinstance(v, tuple) else [v])
    offsets, sizes = (324, 325) if tiled else (273, 279)
    tags[offsets] = (4, [0] * len(parts)); tags[sizes] = (4, [len(p) for p in parts])
    at = 8 + 2 + 12 * len(tags) + 4; tail = b""
    first = at + sum(n for n in (len(v) * {3: 2, 4: 4, 5: 4}[k] for k, v in tags.values()) if n > 4)
    place = first; tags[offsets] = (4, [place + sum(len(p) for p in parts[:i]) for i in range(len(parts))])
    out = b"II*\0" + struct.pack("<IH", 8, len(tags))
    for k in sorted(tags):
        t, v = tags[k]; data = struct.pack("<" + {3: "H", 4: "I", 5: "I"}[t] * len(v), *v)
        out += struct.pack("<HHI", k, t, len(v) // (2 if t == 5 else 1)) + (data.ljust(4, b"\0") if len(data) <= 4 else struct.pack("<I", at + len(tail)))
        if len(data) > 4: tail += data
    return out + b"\0\0\0\0" + tail + b"".join(parts)

def icon(n, bits, kind):
    """An icon (1) or cursor (2) with one random picture and a see-through corner."""
    r = random.Random(bits); colors = 1 << bits if bits < 16 else 0
    line = lambda b: (n * b + 31) // 32 * 4
    data = struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, bits, 0, 0, 0, 0, 0, 0) + b"".join(bytes([r.randrange(256), r.randrange(256), r.randrange(256), 0]) for _ in range(colors))
    data += bytes(r.randrange(256) for _ in range(line(bits) * n)) + b"".join((b"\xf0" + bytes([y]) + b"\0\0\0\0")[:line(1)] for y in range(n))
    return struct.pack("<HHH", 0, kind, 1) + struct.pack("<BBBBHHII", n, n, colors % 256, 0, 1, bits, len(data), 22) + data

def tga(kind, bits, r, way=0):
    return struct.pack("<BBBHHBHHHHBB", 0, 0, kind, 0, 0, 0, 0, 0, 13, 9, bits, way) + bytes(r.randrange(256) for _ in range(13 * 9 * bits // 8))

def with_dots(d, unit, dots): return d[:13] + bytes([unit]) + struct.pack(">HH", dots, dots) + d[18:]

def sheet(data):
    code = base64.b64encode(data).decode()
    rows = " ".join(f'"{code[i:i + 76]}"' for i in range(0, len(code), 76)) or '""'
    return ('(kicad_sch (version 20260623) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols)\n'
            f' (image (at 50 50) (uuid "00000000-0000-4000-8000-000000000002") (data {rows}))\n (sheet_instances (path "/" (page "1"))))\n')

def shown(exe, name, data, tmp, fill=None):
    home = Path(tmp) / (("k" if exe == KICAD else "o") + (fill or "")) / name; home.mkdir(parents=True)
    (home / "a.kicad_sch").write_text(sheet(data))
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1", "KICAD_CONFIG_HOME": str(Path(tmp) / "cfg")}
    if fill: env["MALLOC_PERTURB_"] = fill
    try: p = subprocess.run([exe, "sch", "export", "svg", "-o", "out", "a.kicad_sch"], cwd=home, env=env, capture_output=True, timeout=60)
    except subprocess.TimeoutExpired: return ("time", None, None)
    f = home / "out/a.svg"
    m = re.search(r"<image ([^>]*?)xlink:href=\"data:[^,]*,([^\"]*)\"([^>]*)>", f.read_text(), re.S) if f.exists() else None
    if not m: return (p.returncode, None, None)
    return (p.returncode, " ".join((m[1] + m[3]).split()), base64.b64decode("".join(m[2].split()).rstrip("=") + "=="))

def unseen_apart(png):
    """The file without the colours in its list that are see-through: KiCad has what the memory held there, and another
    one in a drawing sheet than in a schematic."""
    at, out, colors = 8, [], b""
    while at + 12 <= len(png):
        n = int.from_bytes(png[at:at + 4], "big"); kind, data = png[at + 4:at + 8], png[at + 8:at + 8 + n]; at += n + 12
        if kind == b"PLTE": colors = data
        elif kind == b"tRNS": out.append((kind, data, bytes(c for i, c in enumerate(colors) if i // 3 >= len(data) or data[i // 3]))); colors = b""
        else: out.append((kind, data))
    return out + [colors]

def differs(a, b):
    if a[0] != b[0]: return f"exit {a[0]} and {b[0]}"
    if (a[2] is None) != (b[2] is None): return "drawn by one only"
    if a[1] != b[1]: return f"place {a[1]} and {b[1]}"
    if a[2] == b[2] or unseen_apart(a[2]) == unseen_apart(b[2]): return ""
    x, y = (Image.open(io.BytesIO(v[2])) for v in (a, b))
    if x.size != y.size or x.convert("RGBA").tobytes() != y.convert("RGBA").tobytes(): return f"pixels, {x.mode} and {y.mode}"
    return f"bytes only, {x.mode} {len(a[2])} and {y.mode} {len(b[2])}"

def main():
    all_ = {k: v for k, v in pictures().items() if not sys.argv[2:] or k in sys.argv[2:]}
    bad = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as tmp, ThreadPoolExecutor(int(os.environ.get("JOBS", 6))) as pool:
        shown(KICAD, "first", b"", tmp)
        for name, (a, b) in zip(all_, pool.map(lambda n: [shown(e, n, all_[n], tmp) for e in (KICAD, CLI)], all_)):
            why = differs(a, b)
            # KiCad reads WebP on macOS and Windows only, and draws what libwebp makes of it. So does this one everywhere.
            if name.startswith("webp") and not a[2]:
                want, got = (d and Image.open(io.BytesIO(d)).convert("RGBA") for d in (all_[name], b[2]))
                why = "" if got and want.size == got.size and want.tobytes() == got.tobytes() else "not as libwebp has it"
            # KiCad reads on behind the end of a file. Where that decides, it gives another picture with other memory there.
            loose = why and os.name != "nt" and any(differs(a, shown(KICAD, name, all_[name], tmp, fill)) for fill in ("85", "255"))
            bad += bool(why) and not loose
            print(f"{'loose' if loose else 'DIFFERS' if why else 'same':8}{name:16} KiCad {'draws it' if a[2] else 'exit ' + str(a[0])}{'; ' + why if why else ''}", flush=True)
    print(f"{len(all_)} pictures, {bad} different")
    sys.exit(bad > 0)

if __name__ == "__main__": main()
