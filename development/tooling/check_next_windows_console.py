"""Check the installed Next CLI's Unicode input and Ctrl+C in an isolated Win32 console."""

import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import traceback


kernel = C.WinDLL("kernel32", use_last_error=True)
HANDLER = C.WINFUNCTYPE(W.BOOL, W.DWORD)


class Key(C.Structure):
    _fields_ = [("down", W.BOOL), ("repeat", W.WORD), ("vk", W.WORD),
                ("scan", W.WORD), ("char", W.WCHAR), ("controls", W.DWORD)]


class Event(C.Union):
    _fields_ = [("key", Key)]


class InputRecord(C.Structure):
    _fields_ = [("type", W.WORD), ("event", Event)]


def api(name, result, *args):
    fn = getattr(kernel, name)
    fn.restype, fn.argtypes = result, args
    return fn


get_std_handle = api("GetStdHandle", W.HANDLE, W.DWORD)
get_console_mode = api("GetConsoleMode", W.BOOL, W.HANDLE, C.POINTER(W.DWORD))
get_input_count = api("GetNumberOfConsoleInputEvents", W.BOOL, W.HANDLE, C.POINTER(W.DWORD))
flush_input = api("FlushConsoleInputBuffer", W.BOOL, W.HANDLE)
write_input = api("WriteConsoleInputW", W.BOOL, W.HANDLE, C.POINTER(InputRecord), W.DWORD, C.POINTER(W.DWORD))
get_console_processes = api("GetConsoleProcessList", W.DWORD, C.POINTER(W.DWORD), W.DWORD)
set_control_handler = api("SetConsoleCtrlHandler", W.BOOL, HANDLER, W.BOOL)
generate_control_event = api("GenerateConsoleCtrlEvent", W.BOOL, W.DWORD, W.DWORD)


def checked(result):
    if not result:
        raise C.WinError(C.get_last_error())
    return result


def console_processes():
    pids = (W.DWORD * 16)()
    count = checked(get_console_processes(pids, len(pids)))
    assert count <= len(pids)
    return list(pids[:count])


def send_line(handle, text):
    records = []
    for char in text + "\r":
        vk, scan = (0x0D, 0x1C) if char == "\r" else (0xE7, 0)
        for down in (True, False):
            records.append(InputRecord(1, Event(key=Key(down, 1, vk, scan, char, 0))))
    events = (InputRecord * len(records))(*records)
    written = W.DWORD()
    checked(write_input(handle, events, len(events), C.byref(written)))
    assert written.value == len(events)


def count_input(handle):
    count = W.DWORD()
    checked(get_input_count(handle, C.byref(count)))
    return count.value


class Output:
    def __init__(self, child, name):
        self.child = child
        self.path = Path(name)
        self.lines = 0

    def until(self, predicate):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            complete_lines = self.path.read_bytes().split(b"\n")[:-1]
            for line in complete_lines[self.lines:]:
                self.lines += 1
                row = json.loads(line)
                if "error" in row or row.get("type") == "first_turn.error":
                    raise AssertionError(f"CLI returned first-turn error: {row}")
                if predicate(row):
                    return row
            if self.child.poll() is not None:
                raise AssertionError(f"CLI exited early: {self.child.returncode}")
            time.sleep(0.025)
        raise TimeoutError("expected CLI event did not arrive in 10 seconds")


def run(router, example, report):
    console = get_std_handle(-10)
    mode = W.DWORD()
    checked(get_console_mode(console, C.byref(mode)))
    assert mode.value & 3 == 3, f"expected processed line input, got {mode.value:#x}"
    assert os.getpid() in console_processes(), "worker is not attached to its console"
    startup_events = count_input(console)
    checked(flush_input(console))
    report(f"GetConsoleMode(stdin)={mode.value:#x}; cleared {startup_events} startup console records")

    control_events = []

    @HANDLER
    def keep_worker_running(event):
        control_events.append(event)
        return event == 0

    checked(set_control_handler(HANDLER(), False))  # Explicitly enable inherited Ctrl+C delivery.
    checked(set_control_handler(keep_worker_running, True))
    config = json.loads(example.read_text(encoding="utf-8"))
    config["modules"]["model"]["command"][0] = sys.executable
    Path("config.json").write_text(json.dumps(config), encoding="utf-8")
    with open("cli.stdout", "wb") as stdout, open("cli.stderr", "wb") as stderr:
        child = subprocess.Popen([sys.executable, "-I", "-B", "-X", "utf8", "-u", "-m", "yami.cli",
                                  "--router", str(router), "--journal", "journal.jsonl", "--config", "config.json"],
                                 stdin=None, stdout=stdout, stderr=stderr)
        try:
            output = Output(child, "cli.stdout")
            ready = output.until(lambda row: row.get("type") == "first_turn.ready")
            generation = ready["value"]["cli_generation"]
            assert isinstance(generation, str) and str(int(generation)) == generation and int(generation) > 0
            assert child.pid in console_processes(), "CLI is not attached to the worker console"
            report("first_turn.ready received; CLI process attached to isolated console")
            send_line(console, "первая")
            deltas = []

            def receive_turn(row):
                if row.get("type") == "first_turn.delta":
                    deltas.append(row["value"])
                return row.get("type") == "first_turn.done"

            done = output.until(receive_turn)["value"]
            assert done["cli_generation"] == generation
            assert all(part["cli_generation"] == generation for part in deltas)
            assert all(part["turn_id"] == done["turn_id"] for part in deltas), deltas
            response = "".join(part["text"] for part in deltas)
            assert response == "Echo: первая", repr(response)
            report(f"exact response {response!r}; matching first_turn.done")

            time.sleep(0.5)
            assert child.poll() is None and count_input(console) == 0
            report("CLI still running, console input queue empty; sending CTRL_C_EVENT to console")
            start = time.monotonic()
            checked(generate_control_event(0, 0))
            while 0 not in control_events and time.monotonic() - start < 2:
                time.sleep(0.025)
            assert 0 in control_events, "worker did not receive CTRL_C_EVENT in the console"
            report("worker observed CTRL_C_EVENT in the shared console")
            code = child.wait(timeout=max(0, 10 - (time.monotonic() - start)))
            elapsed = time.monotonic() - start
            report(f"CLI exit {code} after {elapsed:.3f}s")
            assert code == 0 and elapsed <= 10
            rows = [json.loads(line) for line in Path("journal.jsonl").read_bytes().splitlines()]
            report(f"last journal action: {rows[-1]['action']}")
            assert rows[-1]["action"] == "router.stop"
            assert Path("cli.stderr").stat().st_size == 0
        finally:
            if child.poll() is None:
                subprocess.run(["taskkill", "/PID", str(child.pid), "/T", "/F"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
                child.wait(timeout=5)


def main():
    if sys.argv[1:2] == ["--worker"]:
        with Path("result.txt").open("w", encoding="utf-8", buffering=1) as log:
            def report(message):
                print(message, file=log, flush=True)

            try:
                run(*(Path(arg).resolve() for arg in sys.argv[2:]), report)
            except Exception:
                traceback.print_exc(file=log)
                return 1
        return 0

    router, example, work = (Path(arg).resolve() for arg in sys.argv[1:])
    work.mkdir()
    env = os.environ.copy()
    env.pop("PYTHONLEGACYWINDOWSSTDIO", None)
    worker = subprocess.Popen([sys.executable, "-I", "-B", str(Path(__file__).resolve()),
                               "--worker", str(router), str(example)],
                              cwd=work, env=env, creationflags=subprocess.CREATE_NEW_CONSOLE)
    try:
        code = worker.wait(timeout=45)
    finally:
        if worker.poll() is None:
            subprocess.run(["taskkill", "/PID", str(worker.pid), "/T", "/F"], check=False, timeout=5)
            worker.wait(timeout=5)
        if (work / "result.txt").exists():
            print((work / "result.txt").read_text(encoding="utf-8"), end="")
    return code


if __name__ == "__main__":
    sys.exit(main())
