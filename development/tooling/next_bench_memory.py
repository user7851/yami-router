"""Resident memory for a local Windows or Linux benchmark process."""

from contextlib import contextmanager
import ctypes
from ctypes import wintypes
from pathlib import Path
import sys


@contextmanager
def resident_memory(pid):
    if sys.platform == "linux":
        # Retain the original proc entry so PID reuse cannot change the target.
        with Path(f"/proc/{pid}/status").open(encoding="ascii", errors="replace") as status:
            def sample():
                status.seek(0)
                sizes = {}
                for line in status:
                    key, _, value = line.partition(":")
                    if key in ("VmRSS", "VmHWM"):
                        amount, unit = value.split()
                        if unit != "kB":
                            raise OSError("unexpected proc memory unit")
                        sizes[key] = int(amount) * 1024
                if sizes.keys() != {"VmRSS", "VmHWM"}:
                    raise OSError("process memory unavailable")
                return sizes["VmRSS"], sizes["VmHWM"]

            yield sample
        return

    if sys.platform != "win32":
        raise OSError("memory sampling requires Windows or Linux")

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
            (name, ctypes.c_size_t) for name in (
                "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
                "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage",
                "PagefileUsage", "PeakPagefileUsage",
            )
        ]

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    memory = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    memory.argtypes = (wintypes.HANDLE, ctypes.POINTER(Counters), wintypes.DWORD)
    memory.restype = wintypes.BOOL
    kernel.OpenProcess.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    kernel.CloseHandle.restype = wintypes.BOOL
    handle = kernel.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())

    def sample():
        counters = Counters()
        counters.cb = ctypes.sizeof(counters)
        if not memory(handle, ctypes.byref(counters), counters.cb):
            raise ctypes.WinError(ctypes.get_last_error())
        return counters.WorkingSetSize, counters.PeakWorkingSetSize

    try:
        yield sample
    finally:
        kernel.CloseHandle(handle)
