#!/usr/bin/env python3
"""Runs the editor's tests that need the real library, KiCad's files or a window.

`cargo test` leaves these out (they are `#[ignore]`). Each runs in a process, a home and a folder of its own,
with fresh copies of KiCad's demo projects, so none can disturb another.

  test-real.py PROGRAM --library LIB --kicad KICAD_SOURCE [--cli KICAD_CLI] [--ours OUR_CLI]
               [--share SHARE_KICAD] [--set NAME=VALUE] [--set-for TEST:NAME=VALUE] [--jobs N]
               [--xvfb FOLDER] [--renderer SEXCRANDR] [NAME...]

Linux gets an X server of its own for the tests that open a window. A Mac and Windows open them on the
screen, which needs someone signed in: give --windows then. Without it they are counted as not run.

With --share, KiCad's own libraries are there too. A test whose files were recorded in KiCad's window
gets them with --set-for; without them it is listed as not run.
"""
import argparse, concurrent.futures as cf, contextlib, hashlib, json, os, pathlib, re, shutil, subprocess, sys, tempfile, threading, time
import editor_fixtures

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument("program")
ap.add_argument("names", nargs="*")
ap.add_argument("--library", required=True)
ap.add_argument("--kicad", required=True, type=pathlib.Path)
ap.add_argument("--cli")
ap.add_argument("--ours")
ap.add_argument("--set", action="append", default=[])
ap.add_argument("--set-for", action="append", default=[])
ap.add_argument("--share", type=pathlib.Path)
ap.add_argument("--jobs", type=int, default=6)
ap.add_argument("--xvfb", type=pathlib.Path, help="the usr folder of an unpacked Xvfb, when it is not installed")
ap.add_argument("--renderer", type=pathlib.Path, help="backplane-sexcrandr with its folders beside it, for the 3D view's tests")
ap.add_argument("--windows", action="store_true", help="on a Mac or Windows: someone is signed in, so run the tests that open a window")
ap.add_argument("--timeout", type=int, default=360, help="seconds for one test; the longest take 180 on a busy machine")
ap.add_argument("--logs", type=pathlib.Path, default=pathlib.Path(tempfile.gettempdir()) / "test-real")
a = ap.parse_args()
here = pathlib.Path(__file__).resolve().parent.parent
linux = sys.platform.startswith("linux")
a.program = str(pathlib.Path(a.program).resolve())
demos, data = a.kicad / "demos", a.kicad / "qa/data"

# What each test says it needs, and whether KICAD_TEST_OUT is to be a folder.
reasons, folders = {}, set()
for f in (here / "src").rglob("*.rs"):
    text = f.read_text()
    for m in re.finditer(r'#\[ignore(?:\s*=\s*"([^"]*)")?\](?:\s*#\[[^\n]*\])*\s*(?:pub(?:\([a-z]+\))?\s+)?(?:async\s+)?fn (\w+)', text):
        reasons.setdefault(m[2], m[1] or "")
        indent = re.match(" *", text[text.rfind("\n", 0, m.start()) + 1:])[0]
        end = re.compile(f"^{indent}}}$", re.M).search(text, m.end())
        body = text[m.end():end.start() if end else None]
        if re.search(r'\bout\)?\.join|KICAD_TEST_OUT"\)[^;\n]*\.join|let to = PathBuf', body) or "folder" in (m[1] or ""):
            folders.add(m[2])

# Tests that need a certain file rather than the usual one. `Of(folder, file)` is a copy of that folder, `to` a
# place in the test's own. AFTER names the test that makes its files, which then runs first.
AFTER = "after"
class Of:
    def __init__(self, folder, file=".", to=None):
        self.folder, self.file, self.to = pathlib.Path(folder), file, to
sch, pcb = data / "eeschema", data / "pcbnew"
new = a.logs / "fixtures"  # The demos in today's format, with their zones filled.
# Made again when this script or the KiCad that makes them is another.
made_by = hashlib.sha256(pathlib.Path(__file__).read_bytes() + f"{a.cli} {a.kicad}".encode()).hexdigest()
if a.cli and not ((new / "done").exists() and (new / "done").read_text() == made_by):
    shutil.rmtree(new, ignore_errors=True)
    for project in ("video", "interf_u", "pic_programmer", "complex_hierarchy", "tiny_tapeout"):
        shutil.copytree(demos / project, new / project)
        for f in (new / project).rglob("*.kicad_sch"):
            subprocess.run([a.cli, "sch", "upgrade", "--force", f], capture_output=True)
        for f in (new / project).glob("*.kicad_pcb"):
            subprocess.run([a.cli, "pcb", "upgrade", "--force", f], capture_output=True)
            subprocess.run([a.cli, "pcb", "drc", "--refill-zones", "--save-board", "-o", os.devnull, f], capture_output=True)
    # What KiCad's command line makes of them, to compare with.
    made = new / "made"
    made.mkdir()
    def kicad(*args):
        subprocess.run([a.cli, *args], capture_output=True, check=True)
    for p in (new / "video/video", new / "complex_hierarchy/complex_hierarchy", sch / "netlists/component_classes/component_classes"):
        kicad("sch", "export", "netlist", "-o", made / f"{p.name}.net", f"{p}.kicad_sch")
    kicad("sch", "export", "bom", "--fields", "Reference,Value,Footprint", "--group-by", "Value,Footprint", "--ref-range-delimiter", "", "-o", made / "complex_hierarchy.csv", new / "complex_hierarchy/complex_hierarchy.kicad_sch")
    (made / "old").mkdir()
    for f in [*pcb.glob("legacy_module/*.kicad_mod"), *(demos / "tiny_tapeout").rglob("*.kicad_mod")]:
        if f.read_text().startswith("(module"):
            shutil.copy(f, made / "old")
    shutil.copytree(made / "old", made / "new.pretty")
    kicad("fp", "upgrade", "--force", made / "new.pretty")
    # Its settings and library tables, which it makes when it first runs.
    (new / "config").mkdir()
    subprocess.run([a.cli, "sch", "erc", "-o", os.devnull, new / "video/video.kicad_sch"], capture_output=True, env=os.environ | {"KICAD_CONFIG_HOME": str(new / "config")})
    # A footprint turned by 90 degrees, with a keepout of its own.
    (made / "keepout.kicad_pcb").write_text("""(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0))
  (footprint "R:K" (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001") (at 10 20 90)
    (property "Reference" "K1" (at 0 -2 90) (layer "F.SilkS") (uuid "00000000-0000-4000-8000-000000000002") (effects (font (size 1 1) (thickness 0.15))))
    (zone (net 0) (net_name "") (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000003") (hatch edge 0.5) (connect_pads (clearance 0)) (min_thickness 0.25)
      (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
      (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 11 21) (xy 14 21) (xy 14 24) (xy 11 24))))))
""")
    # A plane that a routing plan has poured, saved by KiCad. RoutePlan gives such a zone the name "plan:<plane id>".
    (made / "plan").mkdir()
    (made / "plan/plane.kicad_pcb").write_text("""(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6)) (paper "A4")
  (layers (0 "F.Cu" signal) (4 "In1.Cu" power) (6 "In2.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "+1V8")
  (gr_rect (start 0 0) (end 30 30) (stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001"))
  (zone (net 1) (net_name "+1V8") (layer "In1.Cu") (uuid "00000000-0000-4000-8000-000000000002") (name "plan:p-1") (hatch edge 0.5) (priority 2) (connect_pads (clearance 0.2)) (min_thickness 0.25)
    (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 2 2) (xy 22 2) (xy 22 22) (xy 2 22)))))
""")
    kicad("pcb", "upgrade", "--force", made / "plan/plane.kicad_pcb")
    (made / "plan/plane.kicad_plan").write_text(json.dumps({
        "format": 1, "revision": 1, "board": "plane.kicad_pcb", "layers": [], "groups": [], "corridors": [], "splits": [], "notes": [], "constraints": [], "history": [],
        "planes": [{"id": "p-1", "net": "+1V8", "layer": "In1.Cu", "color": "", "outline": [[[2, 2], [22, 2], [22, 22], [2, 22]]], "priority": 2, "reference": "",
                    "status": "routed", "locked": False, "edited": False, "author": "person"}]}))
    # Corpus list for survey_netlist_sheet_paths.
    (made / "sheet_corpus.txt").write_text("\n".join(
        str(new / f"{p}/{p}.kicad_sch") for p in ("video", "complex_hierarchy", "pic_programmer", "interf_u")
    ) + "\n")
    # Real upgraded public KiCad demo sheets + real KiCad CLI SVGs for schematic_junctions_match_svg.
    jroot = made / "junctions"
    for folder, stem, renames in [
        ("video", "video", [("buspci.sch", "bus_pci"), ("ESVIDEO-RVB", "esvideo"), ("pal-ntsc.sch", "pal-ntsc"), ("RAMS", "rams")]),
        ("complex_hierarchy", "complex_hierarchy", [("ampli_ht_vertical", "ampli_ht")]),
        ("pic_programmer", "pic_programmer", []),
    ]:
        shutil.copytree(new / folder, jroot / folder)
        svg_dir = jroot / f"tmp/ts-{folder}"
        svg_dir.mkdir(parents=True, exist_ok=True)
        kicad("sch", "export", "svg", "--no-background-color", "-o", svg_dir, jroot / folder / f"{stem}.kicad_sch")
        for old_t, new_t in renames:
            (svg_dir / f"{stem}-{old_t}.svg").replace(svg_dir / f"{stem}-{new_t}.svg")
    # Back-annotation fixtures from upgraded public demos + real KiCad 17.4 saved complex_hierarchy outputs.
    import json as _json
    ba = made / "backann_174"
    ch_in = ba / "complex_hierarchy_in"
    shutil.copytree(new / "complex_hierarchy", ch_in)
    pro_p = ch_in / "complex_hierarchy.kicad_pro"
    pro_d = _json.loads(pro_p.read_text())
    pro_d.setdefault("schematic", {}).setdefault("annotation", {})["reused_sheet_suffixes"] = True
    pro_p.write_text(_json.dumps(pro_d, indent=2))
    def _swap_pads(txt, ref, swaps):
        blks = re.split(r'(?=\n\t\(footprint )', txt)
        for idx, blk in enumerate(blks):
            if f'(property "Reference" "{ref}"' in blk:
                parts = re.split(r'(?=\(pad ")', blk)
                nets = {}
                for p in parts[1:]:
                    pm, nm = re.match(r'\(pad "([^"]+)"', p), re.search(r'\(net (?:\d+ )?"([^"]*)"\)', p)
                    if pm and nm:
                        nets[pm[1]] = nm[1]
                mp = {x: nets[y] for a, b in swaps for x, y in ((a, b), (b, a))}
                out_p = [parts[0]]
                for p in parts[1:]:
                    pm = re.match(r'\(pad "([^"]+)"', p)
                    if pm and pm[1] in mp:
                        p = re.sub(r'\(net ((?:\d+ )?)"[^"]*"\)', rf'(net \1"{mp[pm[1]]}")', p, count=1)
                    out_p.append(p)
                blks[idx] = "".join(out_p)
                return "".join(blks)
        return txt
    pcb_p = ch_in / "complex_hierarchy.kicad_pcb"
    pcb_t = pcb_p.read_text().replace('(property "Reference" "R202"', '(property "Reference" "R202_V"', 1).replace('(property "Reference" "R302"', '(property "Reference" "R302_H"', 1)
    pcb_t = _swap_pads(_swap_pads(_swap_pads(pcb_t, "U201", [("1", "7"), ("2", "6"), ("3", "5")]), "U301", [("1", "7"), ("2", "6"), ("3", "5")]), "C105", [("1", "2")])
    pcb_p.write_text(pcb_t)
    shutil.copytree(here / "tests/fixtures/real/backann_174/complex_hierarchy", ba / "complex_hierarchy")
    vid_in = ba / "video_in"
    shutil.copytree(new / "video", vid_in)
    vp = vid_in / "video.kicad_pcb"
    vp.write_text(vp.read_text().replace('"/DQ7"', '"/DQ7_Z"'))
    (new / "done").write_text(made_by)
made = new / "made"
real_fixtures = here / "tests/fixtures/real"
histories = new / "histories"
if not (new / "histories.done").exists():
    shutil.rmtree(histories, ignore_errors=True)
    histories.mkdir(parents=True)
    subprocess.run(["tar", "-xzf", str(real_fixtures / "histories.tar.gz"), "-C", str(histories)], check=True)
    (new / "histories.done").touch()
video = Of(new / "video", "video.kicad_pcb")
two = {"KICAD_TEST_FILE": Of(sch / "issue23403", "issue23403.kicad_sch")}
large = {"KICAD_PROBE_ROOT": Of(demos / "jetson-agx-thor-baseboard", "jetson-agx-thor-baseboard.kicad_sch")}
drops = {"KICAD_TEST_BOARDS": [Of(pcb, "teardrop_spike.kicad_pcb"), Of(pcb, "issue25580.kicad_pcb")]}
share = a.share or pathlib.Path("/usr/share/kicad")
libraries = {"KICAD10_SYMBOL_DIR": share / "symbols", "KICAD10_FOOTPRINT_DIR": share / "footprints", "KICAD11_SYMBOL_DIR": share / "symbols", "KICAD11_FOOTPRINT_DIR": share / "footprints"}
badge = {"KICAD_TEST_BOARD": Of(demos / "tiny_tapeout", "tinytapeout-demo.kicad_pcb")}
cm5 = {"KICAD_TEST_BOARD": Of(demos / "cm5_minima", "CM5_MINIMA_3.kicad_pcb")}
def each(*how):
    return [{"KICAD_TEST_HOW": h} for h in how]
# A list runs the test once for each.
own = {
    "classes_are_kicads": {"KICAD_TEST_NETLIST": made / "video.net", "KICAD_TEST_PROJECT": new / "video/video.kicad_pro"},
    "class_labels_reach_kicads_nets": {"KICAD_TEST_NETLIST": made / "component_classes.net", "KICAD_TEST_PROJECT": sch / "netlists/component_classes/component_classes.kicad_pro"},
    "nets_reach_the_same_parts_as_in_kicad": {"KICAD_TEST_SCH": Of(new / "video", "video.kicad_sch"), "KICAD_TEST_NET": made / "video.net"},
    "the_part_list_is_kicads": {"KICAD_TEST_SHEET": Of(new / "complex_hierarchy", "complex_hierarchy.kicad_sch"), "KICAD_TEST_BOM": made / "complex_hierarchy.csv", "KICAD_TEST_GROUP": "Value,Footprint"},
    "old_modules_match_kicads_upgrade": {"KICAD_OLD": made / "old", "KICAD_NEW": made / "new.pretty"},
    "converted_like_kicad": [w | {"KICAD_TEST_BOARD": video} for w in each("poly", "outline", "hull", "zone", "rule", "lines", "tracks")],
    "corners_like_kicads": each("fillet", "chamfer", "dogbone"),
    "mended_like_kicad": each("simplify"), "outset_like_kicad": each("out", "in", "round", "layer grid"),
    "pairs_are_drawn_again": cm5, "pairs_find_their_pads": cm5, "pairs_find_their_pads_backwards": cm5, "pairs_push_aside": cm5,
    "backdrill_swap_and_leave_out_boards_for_174_load_check": {"KICAD_TEST_BACKDRILL_BOARD": pcb / "issue25021/backdrill.kicad_pcb", "KICAD_TEST_BACKDRILL_OUT_DIR": "{at}/home"},
    "padstacks_complex_swap_inner_layers_and_dump_for_174_comparison": {"KICAD_TEST_PADSTACK_BOARD": pcb / "padstacks_complex.kicad_pcb"},
    "parent_dnp_in_bom": {"KICAD_TEST_SHEET": sch / "test_issue24663_sheet_dnp.kicad_sch"},
    "worksheet_logo_capture": {"KB_TEST_WKS": sch / "issue16836/pagelayout_default_ibfeew_logo.kicad_wks", "KB_TEST_PNG": "{at}/logo.png"},
    "a_project_with_every_page_for_kicad": {"BLOOD_SETUP_OUT": "{at}/home"},
    "the_checks_are_those_of_kicads_source": {"KICAD_SOURCE": a.kicad},
    "letters_of_a_footprint": {"KICAD_TEST_FOOTPRINT": Of(share / "footprints/Resistor_SMD.pretty", "R_0603_1608Metric.kicad_mod")},
    "real_custom_pads_come_back": {"KICAD_FOOTPRINTS": share / "footprints"},
    "save_actions_for_cross_platform_validation": {"STRUCTURE_OUTPUT": "{at}/structure"},
    "schematic_properties_undo_together": {"KICAD_TEST_SHEET": Of(sch / "issue22854", "test.kicad_sch")},
    "a_comment_says_what_is_chosen": {"KICAD_PROBE_BOARD": Of(demos / "multichannel", "multichannel_mixer.kicad_pcb")},
    "pin_pad_and_net_both_ways": {"KICAD_PROBE_BOARD": video, "KICAD_PROBE_SHEET": Of(new / "video", "video.kicad_sch")},
    "reused_file_follows_instance": {"KICAD_PROBE_ROOT": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_sch")},
    "a_click_does_not_wait_for_the_class_colours": large, "properties_do_not_wait_for_the_net": large,
    "the_window_goes_on_while_a_host_selects_a_net": large | {"KICAD_PROBE_NET": "GND"},
    "what_is_asked_right_after_an_edit_waits_for_names": large,
    "a_net_of_the_board_opens_a_sheet_that_has_it": {"KICAD_PROBE_BOARD": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_pcb")},
    "the_window_goes_on_while_names_are_looked_up": large, "only_changed_files_are_read_for_the_tree": large,
    "prints_sheets_that_are_not_saved": {"KICAD_TEST_ROOT": Of(sch / "issue23403")},
    "cross_sheet_live_fields": {"KICAD_TEST_FILE": Of(sch / "issue24044", "issue24044.kicad_sch")},
    "separate_project_roots_resolve_cross_sheet_fields": two, "separate_project_roots_scope_ipc_documents": two,
    "separate_project_roots_share_a_child": two, "secondary_top_opens_its_project": two,
    "separate_project_roots_use_board_links_without_the_top_uuid": two,
    "places_as_shown": {"KICAD_TEST_FILE": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_sch")},
    "pages_as_shown": {"KICAD_TEST_FILE": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_sch")},
    "texts_as_shown": {"KICAD_TEST_FILE": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_sch")},
    "letters_in_fonts_of_the_computer": {"KICAD_TEST_FILE": Of(demos / "cm5_minima", "USB.kicad_sch")},
    "a_whole_schematic_is_imported": {"KICAD_TEST_FILE": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_sch")},
    "real_libraries_read_back_the_same": {"KICAD_TEST_LIBRARIES": share / "symbols"},
    "stock_libraries_round_trip": {"KICAD_SHARE": share},
    "a_real_project_is_numbered": {"KICAD_TEST_ROOT": Of(new / "complex_hierarchy", "complex_hierarchy.kicad_sch"), "KICAD_TEST_OPEN": Of(new / "complex_hierarchy", "complex_hierarchy.kicad_sch")},
    "outline_badge_pose": badge, "outline_badge_rewrite": badge,
    "a_real_board_gives_its_names_back": {"KICAD_TEST_BOARD": Of(new / "video", "video.kicad_pcb"), "OUT": "{at}/back"},
    "a_part_with_dimensions_on_a_real_board": {"KICAD_TEST_BOARD": video, "KICAD_TEST_PART": demos / "cm5_minima/CM5IO.pretty/M.2 M Key socket_2230_2242.kicad_mod"},
    "a_real_board_flips_from_top_to_bottom": {"KICAD_TEST_BOARD": video, "KICAD_TEST_TURNS": "100,80"},
    "all_items_of_a_real_board_turn": {"KICAD_TEST_BOARD": video, "KICAD_TEST_TURNS": "100,80,90;60,40,33"},
    "the_same_board_is_appended_twice": {"KICAD_TEST_BOARD": Of(new / "pic_programmer", "pic_programmer.kicad_pcb")},
    "new_tables_are_what_kicad_would_write": {"KICAD_TEST_BOARDS": [video, Of(new / "interf_u", "interf_u.kicad_pcb")]},
    "rings_and_pours_share_one_undo_step": {"KB_TEST_BOARD": video},
    "group_owner_locks_members_and_unlocks_as_one": {"KICAD_TEST_GROUP_BOARD": Of(demos / "multichannel", "multichannel_mixer.kicad_pcb")},
    "whole_group_cut_paste_and_undo": {"KICAD_TEST_GROUP_BOARD": Of(demos / "multichannel", "multichannel_mixer.kicad_pcb")},
    "nets_are_listed_as_in_kicad": {"KICAD_TEST_NETS": demos}, "a_hidden_pin_has_its_icon_when_it_is_revealed": {"KICAD_TEST_NETS": demos},
    "a_real_part_has_its_icons_before_the_names": {"KICAD_TEST_NETS": demos},
    "a_sheet_gets_the_references_that_were_chosen": {"KICAD_TEST_UNSEEN": demos / "jetson-agx-thor-baseboard"},
    "hidden_things_of_real_sheets_are_drawn": {"KICAD_TEST_UNSEEN": demos / "jetson-agx-thor-baseboard"},
    "what_goes_with_the_directive_labels_cannot_be_picked": {"KICAD_TEST_UNSEEN": sch / "netlists/component_classes"},
    "library_symbols_are_as_kicad_has_them": libraries, "all_libraries_are_read": libraries | {"KICAD_TEST_OUT": "{at}/all.txt"},
    "parts_take_another_footprint": libraries | {"KICAD_TEST_BOARD": Of(demos / "jetson-agx-thor-baseboard", "jetson-agx-thor-baseboard.kicad_pcb")},
    "blood_erc_equals_the_cli": libraries | {"KICAD_TEST_BOARD": video, "KICAD_CONFIG_HOME": Of(new / "config")},
    "real_sheets": {"KICAD_TEST_SHEETS": demos / "complex_hierarchy"},
    "power_symbols_are_on_their_nets": {"KICAD_TEST_SHEETS": demos / "complex_hierarchy"},
    "real_sheets_are_renewed_and_put_back": libraries | {"KICAD_TEST_SHEETS": Of(new / "video", "video.kicad_sch")},
    "a_finished_board_has_nothing_unrouted": {"KICAD_TEST_BOARD": video},
    "zone_transaction": {"KICAD_TEST_BOARD": Of(demos / "multichannel", "multichannel_mixer.kicad_pcb")},
    "rings_and_pours_share_one_undo_step": {"KB_TEST_BOARD": Of(pcb, "issue5320.kicad_pcb")},
    "a_keepout_goes_with_its_footprint_in_the_engine": {"KICAD_TEST_BOARD": Of(made, "keepout.kicad_pcb")},
    "insert_and_reopen": libraries,
    "a_placed_symbol_keeps_its_fields_in_order": libraries, "a_part_with_groups_is_placed_and_updated": libraries,
    "annotate_imported_demo": {"KICAD_TEST_FILE": Of(demos / "complex_hierarchy", "complex_hierarchy.kicad_sch", "out/src"), AFTER: "engine::blood::clipboard::import_sheet::tests::a_whole_schematic_is_imported"},
    "teardrops_follow_drags": drops, "teardrops_follow_edits": drops,
    "a_board_follows_its_schematic": {"KICAD_TEST_BOARD": video}, "a_board_that_matches_needs_nothing": {"KICAD_TEST_BOARD": Of(here / "tests/fixtures/real/synced_board", "pic_programmer.kicad_pcb")},
    "vias_of_every_sort_on_a_real_board": {"KICAD_TEST_BOARD": Of(demos / "jetson-agx-thor-baseboard", "jetson-agx-thor-baseboard.kicad_pcb")},
    "a_part_placed_unit_by_unit": libraries, "a_part_turned_over_is_drawn_as_it_is_placed": libraries,
    "a_whole_board_is_copied_and_cut": {"KICAD_TEST_BOARD": video}, "boxes_tables_and_barcodes_move_and_turn": {"KICAD_TEST_BOARD": video},
    "plates_flip_alone": {"KICAD_TEST_BOARD": Of(pcb, "api_kitchen_sink.kicad_pcb")},
    "reads_real_174_saved_library_blocks": {"KICAD_174_BLOCKS_DIR": real_fixtures / "From174.kicad_blocks"},
    "edits_renames_and_deletes_copy_of_real_174_library": {"KICAD_174_BLOCKS_WRITABLE_DIR": Of(real_fixtures / "From174.kicad_blocks")},
    "compare_live_174_placed_cases": {"KICAD_DB_2A_CMP_DIR": Of(real_fixtures / "db_2a_cmp")},
    "place_design_block_content_mode_real_engine_and_undo_redo": {"KICAD_DB_2A_OUT": "{at}/out", "KICAD_DB_2A_BLOCK": real_fixtures / "From174.kicad_blocks/Both174.kicad_block/Both174.kicad_sch"},
    "the_pin_map_is_that_of_kicads_source": {"KICAD_SOURCE": a.kicad},
    "histories_that_kicad_wrote_are_read_and_compared": {"KICAD_HISTORIES": histories},
    "they_lie_as_in_kicad": {"KICAD_TEST_PACK": real_fixtures / "pack"},
    "what_is_chosen_is_told_as_kicad_tells_it": {"KICAD_COMMENT": real_fixtures / "comment/answer.json", "KICAD_COMMENT_FILE": Of(real_fixtures / "comment", "board.kicad_pcb")},
    "erc_on_a_shared_project": {"KICAD_TEST_SHARED": Of(sch / "schematic_object_tests/shared_by_multiple_projects")},
    "matches_released_kicad174_complex_hierarchy_and_video": {"ROW68_BACKANN_DIR": Of(made / "backann_174")},
    "pairs_start_and_end_as_in_kicad": {"KICAD_TEST_PAIRS": real_fixtures / "pairs"},
    "a_pair_is_drawn_in_two_parts": {"KICAD_TEST_PAIRS": real_fixtures / "pairs"},
    "tracks_start_and_end_as_in_kicad": {"KICAD_TEST_TRACKS": real_fixtures / "tracks"},
    "a_board_is_optimized_to_compare": {"KICAD_TEST_IDS": "0a875b76-8130-486c-a455-cf4ba0bc456d 0dc6e63b-ceec-4fb0-84f2-42cdffb0e93f"},
    "live_plan_zone_prevents_duplicate_pour": {"PLAN_BOARD": Of(made / "plan", "plane.kicad_pcb")},
    "a_mirror_is_kicads": {"KICAD_TEST_MIRROR": real_fixtures / "mirror"},
    "a_mirror_about_a_slanted_line_is_kicads": {"KICAD_TEST_MIRROR_AXIS": real_fixtures / "mirror_axis"},
    "schematic_junctions_match_svg": {"KB_JUNCTION_FIXTURES": made / "junctions"},
    "a_selection_grows_as_in_kicad": {"KICAD_TEST_BOARD": Of(real_fixtures / "clips_board", "board.kicad_pcb"), "KICAD_TEST_CLIPS": real_fixtures / "clips"},
    "binary_equals_ascii": {"KB_DXF_PAIRS": real_fixtures / "dxf/hatch"},
    "compare_hatch_lines": {"KB_DXF_PAIRS": real_fixtures / "dxf/hatch"},
    "survey_netlist_sheet_paths": {"KICAD_SHEET_CORPUS": made / "sheet_corpus.txt"},
    "variable_sheet_keeps_its_footprint_when_removing_unmatched_parts": {"KICAD_TEST_BOARD": Of(real_fixtures / "var_sheet", "v.kicad_pcb")},
}
own.update(editor_fixtures.cases(a))
for v in a.set_for:
    test, v = v.split(":", 1)
    if isinstance(own.setdefault(test, {}), dict):
        own[test].update([v.split("=", 1)])
shared = dict(v.split("=", 1) for v in a.set)
if a.renderer:
    shared["BACKPLANE_SEXCRANDR"] = str(a.renderer.resolve())
drawing = threading.Lock()  # The renderer fills the graphics memory, so only one of its tests runs at a time.
listed = subprocess.run([a.program, "--list", "--ignored"], capture_output=True, text=True, cwd=here).stdout
tests = [l[:-6] for l in listed.splitlines() if l.endswith(": test")]
if a.names:
    tests = [t for t in tests if any(n in t for n in a.names)]
a.logs.mkdir(parents=True, exist_ok=True)

def runs(test):
    ways = own.get(test.rsplit("::", 1)[-1], {})
    return [(test, w) for w in (ways if isinstance(ways, list) else [ways])]

def one(work):
    try:
        with drawing if "SexyRendr" in reasons.get(work[0].rsplit("::", 1)[-1], "") else contextlib.nullcontext():
            got = attempt(work)
    except OSError as e:  # Its files are not there. The others still run.
        return work[0], "fixture failed", 0, str(e), ""
    # Not every test says whether KICAD_TEST_OUT is a file or a folder: then the other is tried.
    wrong_kind = r"code: (2|3|5|20|21), kind|os error (2|3|5|20|21)"
    if got[1] and re.search(wrong_kind, got[3]):
        other = attempt(work, True)
        if other[1] == 0 or not re.search(wrong_kind, other[3]):  # What the right kind ends with is the answer.
            got = other
    return got

def attempt(work, other=False):
    test, special = work
    name = test.rsplit("::", 1)[-1]
    why = reasons.get(name, "")
    at = pathlib.Path(tempfile.mkdtemp(prefix="real-"))
    for project in ("video", "interf_u"):
        shutil.copytree(demos / project, at / project)
    (at / "home").mkdir()
    out = at / "out"
    if (name in folders) != other:
        out.mkdir()
    else:
        out = at / "out.kicad_pcb"
    env = {k: v for k, v in os.environ.items() if not k.startswith(("KICAD", "KB_", "BACKPLANE", "XDG_")) and k != "WAYLAND_DISPLAY"}
    env |= {
        "HOME": at / "home", "XDG_CONFIG_HOME": at / "home/.config", "XDG_CACHE_HOME": at / "home/.cache", "XDG_DATA_HOME": at / "home/.local/share",
        "USERPROFILE": at / "home", "APPDATA": at / "home/AppData/Roaming", "LOCALAPPDATA": at / "home/AppData/Local",
        "BP_NO_BOAT": 1, "KICAD_BLOOD_LIB": a.library, "BACKPLANE_ECAD_LIB": a.library,
        "KICAD_TEST_BOARD": at / "video/video.kicad_pcb", "KICAD_TEST_SHEET": at / "video/video.kicad_sch",
        "KICAD_TEST_GROUP_BOARD": at / "video/video.kicad_pcb", "KICAD_TEST_ROOT": at / "video/video.kicad_sch",
        "KICAD_TEST_SHEETS": os.pathsep.join([f"{at}/video/video.kicad_sch", f"{at}/interf_u/interf_u.kicad_sch"]),
        "KB_TEST_BOARD": at / "interf_u/interf_u.kicad_pcb",
        "KICAD_TEST_BOARDS": os.pathsep.join([f"{at}/video/video.kicad_pcb", f"{at}/interf_u/interf_u.kicad_pcb"]),
        "KICAD_TEST_OUT": out, "KB_TEST_VARIANT": data / "eeschema/issue25869/issue25869.kicad_sch",
        "KICAD_REF": a.kicad, "KICAD_QA": a.kicad / "qa",
    }
    if a.cli:
        env |= {"KICAD_CLI": a.cli, "KICAD_ORACLE_CLI": a.cli}
    if a.ours:
        env["KICAD_BLOOD_CLI"] = a.ours
    env |= shared
    copies = {}
    def put(v):
        if isinstance(v, list):
            return os.pathsep.join(map(put, v))
        if isinstance(v, Of):
            if v.folder == pcb:  # Hundreds of boards: only the one that is meant, with its project.
                to = at / "boards"
                to.mkdir(exist_ok=True)
                for f in pcb.glob(pathlib.Path(v.file).stem + ".*"):
                    shutil.copy(f, to)
                return str(to / v.file)
            if v.folder not in copies:
                copies[v.folder] = at / (v.to or f"copy{len(copies)}")
                shutil.copytree(v.folder, copies[v.folder])
            return str(copies[v.folder] / v.file)
        return str(v).replace("{at}", str(at))
    env |= {k: put(v) for k, v in special.items() if k != AFTER}
    run = [a.program, "--include-ignored", "--test-threads=1", "--exact", test]
    if AFTER in special:
        first = [*run[:-1], special[AFTER]]
        subprocess.run(first, env={k: str(v) for k, v in env.items()}, cwd=here, capture_output=True, stdin=subprocess.DEVNULL, timeout=a.timeout)
    if linux and re.search("display|window|desktop", why):
        if a.xvfb:
            env["PATH"] = f"{a.xvfb}/bin:{env['PATH']}"
            env["LD_LIBRARY_PATH"] = f"{a.xvfb}/lib/x86_64-linux-gnu"
        run = ["xvfb-run", "-a", "-s", "-screen 0 1600x1000x24", *run]
    since = time.time()
    how = special.get("KICAD_TEST_HOW", "")
    log = a.logs / (test.replace("::", ".") + f"{how and '-'}{how}.txt")
    with open(log, "w") as f:
        try:
            run = editor_fixtures.prepare(name, run, env, at, here, a.program)
            with editor_fixtures.provider(name, env):
                code = subprocess.run(run, env={k: str(v) for k, v in env.items()}, cwd=here, stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, timeout=a.timeout).returncode
        except (ImportError, OSError, subprocess.CalledProcessError) as e:
            print(e, file=f)
            code = "fixture failed"
        except subprocess.TimeoutExpired:
            code = "too long"
    shutil.rmtree(at, ignore_errors=True)
    said = log.read_text(errors="replace")
    if code == 0 and "1 passed" not in said:
        code = "not run"
    m = re.search(r"panicked at ([^\n]*)\n([^\n]*)", said)
    test += how and f" ({how})"
    return test, code, time.time() - since, f"{m[1]} {m[2]}"[:400] if m else said.strip()[-160:].replace("\n", " ") if code else "", why

work = [w for t in tests for w in runs(t)]
if not (linux or a.windows):
    screen = [w for w in work if re.search("display|window|desktop", reasons.get(w[0].rsplit("::", 1)[-1], ""))]
    work = [w for w in work if w not in screen]
    for test, _ in screen:
        print(f"not run {test}: it opens a window and nobody is signed in")
bad = 0
with cf.ThreadPoolExecutor(a.jobs) as pool:
    for test, code, took, said, why in pool.map(one, work):
        if code != 0:
            bad += 1
            print(f"FAILED {test} ({code}, {took:.0f} s) {said}  [{why}]", flush=True)
        elif took > 60:
            print(f"slow   {test} {took:.0f} s", flush=True)
print(f"{len(work) - bad} of {len(work)} passed" + ("" if linux or a.windows else f", {len(screen)} that open a window not run"))
sys.exit(bad > 0)
