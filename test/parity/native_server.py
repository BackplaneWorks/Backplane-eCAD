"""Start the packaged IPC server through the CLI on Windows and Unix."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import uuid


def connected(endpoint):
    if os.name == "nt":
        import ctypes
        return bool(ctypes.windll.kernel32.WaitNamedPipeW(
            ctypes.c_wchar_p("\\\\.\\pipe\\" + endpoint), 50))
    with socket.socket(socket.AF_UNIX) as client:
        try:
            client.connect(endpoint)
            return True
        except (FileNotFoundError, ConnectionRefusedError):
            return False


def main(cli):
    with tempfile.TemporaryDirectory() as folder:
        env = dict(os.environ, BLOOD_KICAD_BRIDGE=str(Path(folder) / "unused"))
        env.pop("BLOOD_KICAD_NO_BRIDGE", None)
        cmd = [str(Path(cli).resolve()), "api-server"]
        manifest = subprocess.check_output(cmd + ["--describe"], cwd=folder, env=env, timeout=30)
        assert "api-server" in json.loads(manifest)["capabilities"]
        endpoint = "ecad-" + uuid.uuid4().hex if os.name == "nt" else str(Path(folder) / "s")
        with subprocess.Popen(cmd + ["--socket", endpoint, "--idle-exit", "2"],
                              env=env, cwd=folder, stdout=subprocess.PIPE) as proc:
            deadline = time.monotonic() + 30
            ready = False
            while proc.poll() is None and time.monotonic() < deadline:
                if connected(endpoint):
                    ready = True
                    break
                time.sleep(.05)
            output, _ = proc.communicate(timeout=30)
            assert ready and proc.returncode == 0, (proc.returncode, output)
            assert b"Shutting down" in output, output
            assert not connected(endpoint), "listener survived shutdown"
            if os.name != "nt":
                assert not Path(endpoint).exists()
    print("Native IPC discovery, listener and idle shutdown passed")


if __name__ == "__main__":
    main(sys.argv[1])
