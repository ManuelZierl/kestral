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
probes = {
    "pidpath": 'step("path", lib.proc_pidpath(pid, ctypes.create_string_buffer(4096), 4096) > 0)',
    "procargs": '''name = (ctypes.c_int * 3)(1, 49, pid)
data, size = ctypes.create_string_buffer(1 << 20), ctypes.c_size_t(1 << 20)
code = lib.sysctl(name, 3, data, ctypes.byref(size), None, 0)
step("secret", code == 0 and b"KESTRAL_PROBE_SECRET" in data.raw[:size.value])''',
    "pidinfo": 'step("bsdinfo", lib.proc_pidinfo(pid, 3, 0, ctypes.create_string_buffer(1024), 136) > 0)',
    "alloc": 'x = [ctypes.create_string_buffer(1 << 22) for _ in range(8)]; step("alloc", True)',
    "pdfium-load": f'''sys.path.insert(0, {str(here / "site")!r})
import pypdfium2_raw as raw
step("loaded", True)
raw.FPDF_InitLibraryWithConfig(raw.FPDF_LIBRARY_CONFIG(version=2)); step("init", True)
import pypdfium2 as p; step("helpers", True)
d = p.PdfDocument({str(fixture)!r}); step("open", len(d))
print(d[0].get_textpage().get_text_range()[:20])''',
}
os.environ["KESTRAL_PROBE_SECRET"] = "x"
helper = subprocess.Popen([python, "-c", "import time; time.sleep(900)"])
clean = {"PATH": "/usr/bin:/bin"}
for name, profile in rules.items():
    box = ["/usr/bin/sandbox-exec", "-p", profile, python, "-I", "-B"]
    run = subprocess.run([*box, str(here / "extract.py"), "pdf", "5", "1200"], stdin=fixture.open("rb"), capture_output=True, timeout=90, env=clean)
    print("RULE", name, "extract", run.returncode, len(run.stdout), run.stderr.decode()[-300:], flush=True)
    for what, code in probes.items():
        run = subprocess.run([*box, "-c", head + code, str(helper.pid)], capture_output=True, text=True, env=clean)
        print("   PROBE", what, run.returncode, run.stdout.strip(), "|", run.stderr[-700:].replace("\n", " / "), flush=True)
helper.kill()
time.sleep(25)
for report in sorted(glob.glob(os.path.expanduser("~/Library/Logs/DiagnosticReports/*.ips")))[:4]:
    body = json.loads(pathlib.Path(report).read_text().split("\n", 1)[1])
    images = body["usedImages"]
    print("CRASH", report, body.get("termination"), body.get("asi"), body.get("exception"))
    for thread in body["threads"]:
        if thread.get("triggered"):
            for frame in thread["frames"][:18]:
                print("   FRAME", images[frame["imageIndex"]].get("name"), frame.get("symbol"), frame.get("imageOffset"))
