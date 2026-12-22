"""Temporary: which macOS memory measure and sandbox rule the parser tolerates."""
import ctypes, pathlib, subprocess, sys, tempfile
here = pathlib.Path(__file__).resolve().parent / "dist/backend"
source = (here / "extract.py").read_text()
report = '''
import atexit, ctypes, os, resource, sys
def report():
    lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    usage = (ctypes.c_uint64 * 64)()
    code = lib.proc_pid_rusage(os.getpid(), 0, ctypes.byref(usage))
    lib.mach_task_self.restype = ctypes.c_uint32
    info, count = (ctypes.c_uint32 * 128)(), ctypes.c_uint32(128)
    task = lib.task_info(lib.mach_task_self(), 22, ctypes.byref(info), ctypes.byref(count))
    raw = bytes(info)
    print("REPORT maxrss_mib", resource.getrusage(resource.RUSAGE_SELF).ru_maxrss >> 20,
          "pid_rusage", code, usage[9] >> 20, "task_vm_info", task, count.value,
          "footprint_mib", int.from_bytes(raw[144:152], "little") >> 20, file=sys.stderr, flush=True)
atexit.register(report)
_exit = os._exit
def noisy(code):
    report(); print("WATCHER", file=sys.stderr, flush=True); _exit(code)
os._exit = noisy
'''
new = "(version 1)(allow default)(deny process-info*)"
old = "(version 1)(allow default)"
python = __import__("os").path.realpath(sys._base_executable)
for fixture in sorted(pathlib.Path(sys.argv[1]).iterdir()):
    for name, profile in (("old", old), ("new", new)):
        for watch in (True, False):
            text = source if watch else source.replace("        threading.Thread(target=watch_memory, daemon=True).start()", "        pass")
            script = here / "probe.py"
            script.write_text(report + text)
            run = subprocess.run(["/usr/bin/sandbox-exec", "-p", profile, python, "-I", "-B", str(script),
                                  fixture.suffix[1:], "5", "1200"], stdin=fixture.open("rb"), capture_output=True, timeout=90)
            print(fixture.name, name, "watch" if watch else "nowatch", "exit", run.returncode, "out", len(run.stdout),
                  run.stderr.decode()[-500:].replace("\n", " / "), flush=True)
