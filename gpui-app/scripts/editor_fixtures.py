"""Inputs for the editor integrations in test-real.py.

Set KICAD_TEST_PROJECTS to the board corpus, KICAD11_DATA to KiCad 11's
qa/data directory and BLOOD_LINE_CASES to the transmission line recording.
The upstream QFP plugin requires kicad-python on the Python search path.
"""
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import importlib.util
import threading
import os
from pathlib import Path
import shutil
import subprocess
import sys


def cases(a):
    data = a.kicad / "qa/data"
    projects = Path(os.environ.get("KICAD_TEST_PROJECTS", Path.home() / "Documents/kicad-boards")).resolve()
    qpp = projects / "Quad_Power_Profiler/boards/quad_power_profiler"
    stem = projects / "usb-test-board/usb-test-board"
    if not stem.with_suffix(".kicad_sch").exists():
        stem = projects / "fast-computer-condom/fast-computer-condom"
    team = {}
    if a.cli:
        cli = Path(a.cli)
        team["KICAD_MDW_GIT"] = cli.with_name("kicad-mdw-git" + cli.suffix)
        if sys.platform.startswith("linux"):
            team["LD_LIBRARY_PATH"] = cli.parent.parent / "lib"
    return {
        "team_library_format_upgrade": team.copy(),
        "team_library_update_and_history": team.copy(),
        "workspace_git_backend": team.copy(),
        "wizard_qfp_generation_reset_export": {"KICAD_WIZARD_TEST_DIR": data / "pcbnew/wizards"},
        "import_allegro_package_with_native_cli": {"KICAD_QA": os.environ.get("KICAD11_DATA", data)},
        "import_project_window": {"ECAD_IMPORT_FILE": data / "pcbnew/plugins/allegro/boards/rects/rects.brd"},
        "many_sizes_and_delays_are_kicads": {
            "BLOOD_LINE_CASES": os.environ.get("BLOOD_LINE_CASES", Path(__file__).resolve().parents[1] / "tests/fixtures/line/recorded.txt")
        },
        "five_comparator_units_one_package": {"KB_TEST_POWER": qpp / "power.kicad_sch"},
        "qpp_channel_paths": {"KICAD_TEST_SHEET": qpp / "quad_power_profiler.kicad_sch"},
        "moved_repeated_sheet_keeps_child_references_and_board_links": {"KICAD_TEST_ROOT": qpp / "quad_power_profiler.kicad_sch"},
        "schematic_commit_covers_child_sheet": {"KB_TEST_QPP_DIR": qpp},
        "embedded_worksheet_on_board_and_schematic": {"KB_TEST_FCC": stem},
    }


def prepare(name, run, env, at, here, program):
    if name == "import_project_window":
        # This driver starts its own X server and GTK portal.
        return [sys.executable, here / "scripts/test-import-window.py", program, env["ECAD_IMPORT_FILE"]]
    if name in ("workspace_git_backend", "team_library_update_and_history") and "KICAD_MDW_FIXTURE" not in env:
        helper = env.get("KICAD_MDW_GIT")
        if helper:
            app = Path(helper).parent.parent
            share = app / ("SharedSupport" if (app / "SharedSupport").is_dir() else "share/kicad")  # KiCad.app or not
            symbol = share / "template/Edgeberry_Cartridge/Edgeberry.kicad_sym"
            if symbol.is_file():
                seed = at / "seed"
                def git(*args):
                    subprocess.run(["git", *args], cwd=at, check=True, capture_output=True,
                                   env={k: str(v) for k, v in env.items()}, timeout=20)
                git("init", "-q", "-b", "main", "seed")
                shutil.copyfile(symbol, seed / "Fixture.kicad_sym")
                git("-C", "seed", "add", "Fixture.kicad_sym")
                git("-C", "seed", "-c", "user.name=Alex", "-c", "user.email=person@example.com",
                    "commit", "-qm", "Test fixture")
                git("clone", "--bare", "seed", "remote.git")
                env["KICAD_MDW_FIXTURE"] = seed
    return run


@contextmanager
def provider(name, env):
    """Serve KiCad's WebView sample locally. Requires zstandard and backplane-browser."""
    if name not in ("remote_symbols_window", "remote_provider_live"):
        yield
        return
    if "BACKPLANE_BROWSER" in os.environ:
        env.setdefault("BACKPLANE_BROWSER", os.environ["BACKPLANE_BROWSER"])
    if "KICAD_PROVIDER_TEST_URL" in env:
        yield
        return
    source = Path(env["KICAD_REF"]) / "utils/webview_test/server/webview_test_server.py"
    spec = importlib.util.spec_from_file_location(f"_provider_{name}", source)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    try:
        spec.loader.exec_module(module)
        state = module._ServerState(config_path=module._DEFAULT_CONFIG)
        handler = module._build_handler(state)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            env["KICAD_PROVIDER_TEST_URL"] = f"http://127.0.0.1:{server.server_port}/"
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                yield
            finally:
                server.shutdown()
                thread.join()
    finally:
        sys.modules.pop(spec.name, None)
