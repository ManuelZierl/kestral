"""Temporary: the narrowest self-only rule pdfium needs, and what it exposes."""
import os, pathlib, subprocess, sys
here = pathlib.Path(__file__).resolve().parent / "dist/backend"
python = os.path.realpath(sys._base_executable)
fixtures = pathlib.Path(sys.argv[1])
spy = '''
import ctypes, sys
lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
pid = int(sys.argv[1])
path = ctypes.create_string_buffer(4096)
a = lib.proc_pidpath(pid, path, 4096)
name = (ctypes.c_int * 3)(1, 49, pid)
data, size = ctypes.create_string_buffer(1 << 20), ctypes.c_size_t(1 << 20)
b = lib.sysctl(name, 3, data, ctypes.byref(size), None, 0)
info = ctypes.create_string_buffer(1024)
c = lib.proc_pidinfo(pid, 3, 0, info, 136)
usage = (ctypes.c_uint64 * 64)()
d = lib.proc_pid_rusage(pid, 0, ctypes.byref(usage))
print("path", a > 0, "procargs", b == 0 and size.value > 4, "secret", b == 0 and b"KESTRAL_PROBE_SECRET" in data.raw[:size.value],
      "bsdinfo", c > 0, "rusage", d == 0)
'''
os.environ["KESTRAL_PROBE_SECRET"] = "x"
victim = subprocess.Popen(["/bin/sleep", "600"])
helper = subprocess.Popen([python, "-c", "import time; time.sleep(600)"])
base = "(version 1)(allow default)"
deny = base + "(deny process-info*)"
rules = {"none": base, "deny": deny, "self-all": deny + "(allow process-info* (target self))"}
for op in ("pidinfo", "rusage", "codesignature", "dirtycontrol", "setcontrol", "pidfdinfo", "pidfileportinfo", "listpids", "ledger"):
    rules["self-" + op] = deny + f"(allow process-info-{op} (target self))"
rules["same-sandbox"] = deny + "(allow process-info* (target same-sandbox))"
clean = {"PATH": "/usr/bin:/bin"}
for name, profile in rules.items():
    box = ["/usr/bin/sandbox-exec", "-p", profile, python, "-I", "-B"]
    pdf = []
    for fixture in ("annual-report.pdf", "invoice-scan.pdf"):
        run = subprocess.run([*box, str(here / "extract.py"), "pdf", "5", "1200"], stdin=(fixtures / fixture).open("rb"),
                             capture_output=True, timeout=90, env=clean)
        pdf.append((run.returncode, len(run.stdout), run.stderr.decode()[-150:]))
    print("RULE", name, pdf, flush=True)
    for who, pid in (("other", helper.pid), ("sleep", victim.pid)):
        run = subprocess.run([*box, "-c", spy, str(pid)], capture_output=True, text=True, env=clean)
        print("  ", who, run.returncode, run.stdout.strip(), run.stderr[-150:], flush=True)
victim.kill(); helper.kill()
