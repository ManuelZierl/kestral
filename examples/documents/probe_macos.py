"""Temporary: what crashes in the real macOS profile, and what a self rule exposes."""
import glob, json, os, pathlib, re, subprocess, sys, time
root = pathlib.Path(__file__).resolve().parents[2]
here = pathlib.Path(__file__).resolve().parent / "dist/backend"
python = os.path.realpath(sys._base_executable)
fixture = pathlib.Path(sys.argv[1]) / "annual-report.pdf"
rust = (root / "crates/mcp-adapter/src/stdio/macos_sandbox.rs").read_text()
base = re.search(r'BASE_PROFILE: &str = r#"(.*?)"#;', rust, re.S)[1] + "(allow file-read* file-map-executable process-exec)(allow file-write* (subpath \"/private/tmp\"))"
rules = {"kestral": base}
for op in ("*", "-pidinfo"):
    rules["kestral+self" + op] = base + f"(allow process-info{op} (target self))"
head = '''
import faulthandler, signal, sys
faulthandler.register(signal.SIGTRAP, all_threads=True, chain=True)
import ctypes
lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
pid = int(sys.argv[1])
def step(name, value): print(name, value, end="; ", flush=True)
'''
spy = '''
def look(who, target):
    name = (ctypes.c_int * 3)(1, 49, target)
    data, size = ctypes.create_string_buffer(1 << 20), ctypes.c_size_t(1 << 20)
    code = lib.sysctl(name, 3, data, ctypes.byref(size), None, 0)
    raw = data.raw[:size.value] if code == 0 else b""
    step(who, dict(sysctl=code, size=len(raw), args=b"KESTRAL_PROBE_ARG" in raw, secret=b"KESTRAL_PROBE_SECRET" in raw,
         path=lib.proc_pidpath(target, ctypes.create_string_buffer(4096), 4096) > 0,
         bsd=lib.proc_pidinfo(target, 3, 0, ctypes.create_string_buffer(1024), 136) > 0))
import os
look("other", pid); look("parent", os.getppid())
'''
os.environ["KESTRAL_PROBE_SECRET"] = "x"
helper = subprocess.Popen([python, "-c", "import time; time.sleep(900)", "KESTRAL_PROBE_ARG"])
clean = {"PATH": "/usr/bin:/bin"}
rules = {"control": "(version 1)(allow default)", **rules, "kestral+same-sandbox*": base + "(allow process-info* (target same-sandbox))"}
for name, profile in rules.items():
    box = ["/usr/bin/sandbox-exec", "-p", profile, python, "-I", "-B"]
    run = subprocess.run([*box, "-c", head + spy, str(helper.pid)], capture_output=True, text=True, env=clean)
    print("RULE", name, run.returncode, run.stdout.strip(), run.stderr[-200:], flush=True)
    for extra in ({}, {"OS_ACTIVITY_MODE": "disable"}, {"OS_ACTIVITY_MODE": "disable", "OS_LOG_DISABLE": "1"}):
        run = subprocess.run([*box, str(here / "extract.py"), "pdf", "5", "1200"], stdin=fixture.open("rb"), capture_output=True, timeout=90, env=clean | extra)
        print("   PROBE extract", extra, run.returncode, len(run.stdout), run.stderr.decode()[-200:], flush=True)
helper.kill()
