"""Runs the demo build on a hidden Windows desktop and drives it with a Node script.

    python tools/hidden/run.py tools/hidden/check.mjs

Nothing appears on the real desktop or takes focus. Only the demo build is run: starting a real
one would tell a GMinder that's already open to show its window.
"""

import ctypes
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from ctypes import wintypes
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DESKTOP = "gminder_test"
GENERIC_ALL = 0x10000000

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
user32.CreateDesktopW.restype = wintypes.HANDLE
user32.CloseDesktop.argtypes = [wintypes.HANDLE]
kernel32.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]


class StartupInfo(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("reserved", wintypes.LPWSTR),
        ("desktop", wintypes.LPWSTR),
        ("title", wintypes.LPWSTR),
        *[(f"unused{i}", wintypes.DWORD) for i in range(8)],
        ("show", wintypes.WORD),
        ("reserved2_size", wintypes.WORD),
        ("reserved2", ctypes.c_void_p),
        ("stdin", wintypes.HANDLE),
        ("stdout", wintypes.HANDLE),
        ("stderr", wintypes.HANDLE),
    ]


class ProcessInfo(ctypes.Structure):
    _fields_ = [
        ("process", wintypes.HANDLE),
        ("thread", wintypes.HANDLE),
        ("pid", wintypes.DWORD),
        ("tid", wintypes.DWORD),
    ]


def build() -> str:
    """Builds the demo and returns the path of the exe that cargo reports."""
    output = subprocess.run(
        ["cargo", "build", "--features", "demo", "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True, encoding="utf-8",
    ).stdout
    messages = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
    return next(m["executable"] for m in reversed(messages) if m.get("executable"))


def main() -> int:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    data = tempfile.mkdtemp(prefix="gminder-hidden-")
    try:
        # A copy, so that a build running at the same time can't swap the exe for a real one.
        exe = shutil.copy(build(), os.path.join(data, "demo.exe"))
        desktop = user32.CreateDesktopW(DESKTOP, None, None, 0, GENERIC_ALL, None)
        if not desktop:
            sys.exit("Couldn't make a hidden desktop, so the app wasn't started.")
        os.environ.update(
            LOCALAPPDATA=data,
            APPDATA=data,
            WEBVIEW2_USER_DATA_FOLDER=os.path.join(data, "webview"),
            WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9444",
        )
        startup = StartupInfo(cb=ctypes.sizeof(StartupInfo), desktop=DESKTOP)
        app = ProcessInfo()
        command = ctypes.create_unicode_buffer(f'"{exe}"')
        if not kernel32.CreateProcessW(
            exe, command, None, None, False, 0, None, None,
            ctypes.byref(startup), ctypes.byref(app),
        ):
            sys.exit(f"Couldn't start the app: error {ctypes.get_last_error()}")
        try:
            return subprocess.run(["node", sys.argv[1]], timeout=60).returncode
        finally:
            kernel32.TerminateProcess(app.process, 0)
            kernel32.WaitForSingleObject(app.process, 5000)
            kernel32.CloseHandle(app.thread)
            kernel32.CloseHandle(app.process)
            user32.CloseDesktop(desktop)
    finally:
        # WebView2's own processes take a moment to exit and let go of their files.
        for _ in range(40):
            shutil.rmtree(data, ignore_errors=True)
            if not os.path.exists(data):
                break
            time.sleep(0.25)
        else:
            print("Couldn't delete", data)


if __name__ == "__main__":
    sys.exit(main())
