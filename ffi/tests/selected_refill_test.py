"""Run with LIBRARY. RefillBoard for some zones, with the rings and neighbours that `selected_rings` adds."""
import ctypes as c
import json
import sys

V, NEW, ABOVE, REST = (f"1000000{i}-0000-4000-8000-00000000000{i}" for i in range(1, 5))
FILL = '(connect_pads (clearance 0.2)) (min_thickness 0.2) (fill yes)'
AREA = '(polygon (pts (xy 1 1) (xy 29 1) (xy 29 9) (xy 1 9)))'
SAVED = '(filled_polygon (layer "In2.Cu") (pts (xy 1 1) (xy 29 1) (xy 29 9) (xy 1 9)))'


def board(copper):
    return f'''(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
 (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal))
 (via (at 25 5) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (remove_unused_layers yes) (keep_end_layers yes)
  (free yes) (zone_layer_connections "In2.Cu") (net "A") (uuid "{V}"))
 (zone (net "A") (layer "In1.Cu") (uuid "{NEW}") {FILL} {AREA})
 (zone (net "B") (layer "In1.Cu") (uuid "{ABOVE}") (priority 1) (connect_pads (clearance 0.2)) (min_thickness 0.2)
  (fill yes (island_removal_mode 1)) (polygon (pts (xy 3 3) (xy 8 3) (xy 8 7) (xy 3 7))))
 (zone (net "A") (layer "In2.Cu") (uuid "{REST}") {FILL} {AREA} {copper}))'''.encode()


def check(lib, copper):
    data, doc = board(copper), c.c_uint64()
    assert lib.kb_doc_open_bytes(data, len(data), c.byref(doc)) == 1

    def refill(expected=1, **request):
        raw, size, op = json.dumps(dict(base_seq=0, **request)).encode(), c.c_uint64(), b"RefillBoard"
        args = doc, op, len(op), raw, len(raw)
        rc = lib.kb_doc_engine_dispatch(*args, None, 0, c.byref(size))
        if expected != 1:
            assert rc == expected, rc
            return None
        assert rc == -5, rc
        buf = c.create_string_buffer(size.value)
        assert lib.kb_doc_engine_dispatch(*args, buf, len(buf), c.byref(size)) == 1
        return json.loads(buf.raw[:size.value])

    try:
        plain = refill(uuids=[NEW])
        some = refill(uuids=[NEW], selected_rings=True)
        # Without the flag nothing is new, and the pours are the same either way.
        assert plain["rings"] == [] and not plain["selected_rings"] and plain["neighbours"] == []
        assert some["selected_rings"] is True and some["replacements"] == plain["replacements"]
        assert [r["uuid"] for r in some["replacements"]] == [NEW]
        want = ["In1.Cu", "In2.Cu"] if copper else ["In1.Cu"]
        assert some["rings"] == [{"uuid": V, "layers": want}], some["rings"]
        assert [r["uuid"] for r in some["neighbours"]] == [ABOVE]
        whole = refill()
        assert not whole["selected_rings"] and whole["neighbours"] == [] and len(whole["replacements"]) == 3
        by_id = {r["uuid"]: r for r in whole["replacements"]}
        assert by_id[NEW] == some["replacements"][0] and by_id[ABOVE] == some["neighbours"][0]
        absent = refill(uuids=[V], selected_rings=True)
        assert absent["replacements"] == absent["rings"] == absent["neighbours"] == []
        for teardrops in (False, True):
            refill(-13, selected_rings=True, teardrops=teardrops)
            refill(-13, selected_rings=True, teardrops=teardrops, uuids=[])
        refill(-13, selected_rings=True, teardrops=True, uuids=[NEW])
    finally:
        assert lib.kb_doc_close(doc) == 1


if __name__ == "__main__":
    lib = c.CDLL(sys.argv[1])
    lib.kb_doc_open_bytes.argtypes = [c.c_char_p, c.c_size_t, c.POINTER(c.c_uint64)]
    lib.kb_doc_engine_dispatch.argtypes = [c.c_uint64, c.c_char_p, c.c_size_t, c.c_char_p, c.c_size_t,
                                           c.c_char_p, c.c_size_t, c.POINTER(c.c_uint64)]
    lib.kb_doc_close.argtypes = [c.c_uint64]
    for copper in ("", SAVED):
        check(lib, copper)
    print("selected refill: rings, neighbours, plain replies and refusals passed")
