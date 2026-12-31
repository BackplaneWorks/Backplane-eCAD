"""Compare unopened-board requests before and after opening a different PCB."""
import sys
import tempfile
import time

from oracle_diff import B, C, CO, RUNTIME, Side, ld

RULES = [B + name for name in (
    "GetCustomDesignRules", "SetCustomDesignRules", "SetBoardDesignRules", "InjectDrcError",
)] + [CO + "EditCustomRules"]
PLANS = ["kiapi.backplane.plan." + name for name in (
    "GetPlan", "ProposePlan", "UpdatePlan", "ApprovePlan", "VerifyPlan", "RoutePlan",
    "StopPlanRouting", "SelectPlanItems",
)] + ["kiapi.backplane.ReplicateLayout"]


def check_requests(send, opened=True):
    missing = "not-open-here.kicad_pcb"
    request = ld(1, b"\x08\x03" + ld(4, missing))
    answers = {}
    for method in RULES + PLANS:
        payload = request
        if method.endswith(".ReplicateLayout"):
            # KiCad checks for a source channel before looking up the PCB.
            payload += ld(2, "Channel 1") + b"\x18\x02" + ld(4, ld(1, "Channel 2"))
        code, why = send(method, payload)[:2]
        if opened:
            expected = "AS_BAD_REQUEST", f"the requested document {missing} is not open"
        else:
            # The native server appends help for finding available commands.
            expected = "AS_UNHANDLED", f"no handler available for request of type {method}"
            why = why.split(";", 1)[0]
        assert (code, why) == expected, (method, code, why)
        answers[opened, method] = code, why
    return answers


def probe(tag, command, root, board):
    side = Side(tag, command, root, board)
    try:
        # The reference can bind its socket before the handlers are ready.
        for _ in range(100):
            code, why = side.ask(C + "Ping", b"")[:2]
            if code != "AS_NOT_READY":
                break
            time.sleep(0.05)
        assert code == "AS_OK", (tag, code, why)
        answers = check_requests(side.ask, opened=False)
        reply = side.ask(C + "OpenDocument", b"\x08\x03" + ld(2, side.path))
        assert reply[0] == "AS_OK", (tag, reply[:2])
        answers.update(check_requests(side.ask))
        return answers
    finally:
        side.close()


def main(server, board):
    with tempfile.TemporaryDirectory() as root:
        ref = probe("reference", [RUNTIME + "/bin/kicad-cli", "api-server"], root, board)
        ours = probe("native", [server], root, board)
        for key, expected in ref.items():
            if ours[key] != expected:
                print(key, expected, ours[key])
        assert ours == ref
        print(len(ref), "unopened board replies match")


if __name__ == "__main__":
    main(*sys.argv[1:])
