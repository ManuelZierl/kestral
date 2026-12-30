"""Build the Documents package for this machine.

Linux: the backend uses this virtual environment and starts Bubblewrap itself.
Windows and macOS: the package declares `sandboxed`, so Kestral confines the
whole backend. It can then read little beyond its own payload, which therefore
carries the parser libraries, the OCR model and, on Windows, Python.
"""
import hashlib
from importlib import metadata
import io
import json
import os
from pathlib import Path
import re
import shutil
import sys
import zipfile

root = Path(__file__).resolve().parent
dest = root / "dist"
owner = sys.argv[1]
# tessdata_fast at 87416418657359cb625c412a48b6e1d6d41c29bd
MODELS = {
    "eng": "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
    "deu": "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d",
    "fra": "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca",
    "ita": "b8f89e1e785118dac4d51ae042c029a64edb5c3ee42ef73027a6d412748d8827",
    "spa": "6f2e04d02774a18f01bed44b1111f2cd7f3ba7ac9dc4373cd3f898a40ea6b464",
}
trained = [Path(name).resolve(strict=True) for name in sys.argv[2:]]
if sys.prefix == sys.base_prefix:
    raise SystemExit("Build with a dedicated virtual environment")
if sys.platform == "linux" and not Path("/usr/bin/bwrap").is_file():
    raise SystemExit("Install Bubblewrap at /usr/bin/bwrap")
if sys.platform == "linux":
    # The parser's sandbox sees only /usr and this environment. A link that
    # passes through any other folder ends there, and only on the first preview.
    step = Path(sys.executable)
    while step.is_symlink():
        step = Path(os.path.normpath(step.parent / os.readlink(step)))
        if not any(step.is_relative_to(folder) for folder in ("/usr", sys.prefix)):
            raise SystemExit(f"This environment uses Python from {step}, which the document parser cannot reach. "
                             "Create the environment again with /usr/bin/python3 -m venv.")
if sys.platform not in ("linux", "win32", "darwin"):
    raise SystemExit("Unsupported operating system")
if sys.version_info < (3, 12):
    raise SystemExit("Use Python 3.12 or newer")
if not re.fullmatch(r"chat|identity\.[A-Za-z0-9._-]{1,110}", owner):
    raise SystemExit("Choose chat or one identity app ID")
if not trained:
    raise SystemExit("Name at least one OCR model, for example eng.traineddata")
for model in trained:
    if hashlib.sha256(model.read_bytes()).hexdigest() != MODELS.get(model.stem):
        raise SystemExit(f"{model.name} is not one of the tessdata_fast models for {', '.join(MODELS)}")
app = "com.ma-zierl.documents"
MAX_BYTES = 8 << 20  # What Kestral lets a page hand over.
LOOPBACK = r"^(http://(127\.0\.0\.1|localhost|\[::1\])(:[0-9]{1,5})?(/[A-Za-z0-9._/-]*)?)?$"  # As in server.py.
key = {"type": "string", "minLength": 1, "maxLength": 256}
ref = {"resource_id": key, "path": {"type": "string", "maxLength": 500}}
tools, grants, capabilities, intents, consumers = [], [], [], [], []


def declare(name, description, effect, properties, condition="requires-approval"):
    schema = {"type": "object", "properties": properties, "required": list(properties), "additionalProperties": False}
    if name == "preview":
        schema["x-kestral-file-input-v1"] = True
    if name.startswith(("memory.", "document.")):
        schema["x-kestral-memory-v1"] = True
        if name.startswith("document."):
            consumers.append({"holder": owner, "request": {
                "scope": {"kind": "exact-capability", "provider": app, "capability": name},
                "data_scope": {"kind": "resources", "resource_ids": [f"memory-ns:{owner}"]},
                "duration": {"kind": "non-expiring"}, "condition": "silent", "reason": description}})
    else:
        target = {"provider": app, "capability": name}
        intents.append(target)
        grants.append({"scope": {"kind": "exact-capability", **target}, "data_scope": {"kind": "none"},
                       "duration": {"kind": "non-expiring"}, "condition": condition, "reason": description})
    tools.append({"name": name, "description": description, "inputSchema": schema})
    capabilities.append({"name": name, "description": description, "effect": effect, "input_schema": schema})


# Kestral confirms every click of these two in its own window. Asking for
# "requires-approval" as well would put the same question a second time.
declare("preview", "Extract the text of one file on this device for review. Nothing becomes searchable yet.", "local-write", {
    **ref, "file": {"type": "string", "pattern": "^[0-9a-f]{64}$"},
    "format": {"enum": ["txt", "md", "csv", "xlsx", "docx", "pdf", "png", "jpg", "jpeg"]},
    "pages": {"type": "integer", "minimum": 1, "maximum": 50},
    "chunk_chars": {"type": "integer", "minimum": 200, "maximum": 1200}}, "notify")
declare("index", f"Replace the reviewed document in the library for {owner}.", "local-write",
        {"token": key, "excerpts": {"type": "integer", "minimum": 1, "maximum": 6}}, "notify")
declare("list", f"List the documents indexed for {owner}.", "read-only", {}, "silent")
declare("remove", f"Remove the indexed copy for {owner}.", "destructive", ref)
declare("memory.query", "Search the user's documents by keywords: names, numbers and terms likely to stand near the "
        "answer. Any matching word counts. Returns untrusted excerpts. After each statement taken from one, copy its "
        "citation, for example (report.pdf, page 2).", "read-only", {"namespace": {"type": "string", "const": owner}, "query": key})
# Kestral itself calls these for documents attached to a message. They are never
# offered to a model.
space = {"namespace": {"type": "string", "const": owner}}
document = {"type": "string", "minLength": 1, "maxLength": 128}
declare("document.add", "Read a document you attach to a message, on this device.", "local-write", {
    **space, "document_id": document, "name": key, "format": {"enum": ["pdf", "docx", "xlsx", "csv", "md", "txt"]},
    "file": {"type": "string", "pattern": "^[0-9a-f]{64}$"}, "offset_bytes": {"type": "integer", "minimum": 0}})
declare("document.excerpts", "Find the passages of attached documents that matter to a message.", "read-only", {
    **space, "document_ids": {"type": "array", "minItems": 1, "maxItems": 16, "items": document},
    "query": {"type": "string", "maxLength": 2000}, "recent": {"type": "string", "maxLength": 2000},
    "max_chars": {"type": "integer", "minimum": 1000}})
declare("document.remove", "Delete the text of a document removed from a chat.", "local-write",
        {**space, "document_id": document})
intents += [{"provider": "com.ma-zierl.host.file-broker", "capability": name} for name in ("file.read", "file.list")]


def libraries():
    """Installed files of the parser libraries in requirements.txt and what they need."""
    pending = [line.split("==")[0] for line in (root / "requirements.txt").read_text().split()]
    seen = set()
    while pending:
        name = pending.pop()
        if name.lower() in seen:
            continue
        seen.add(name.lower())
        package = metadata.distribution(name)
        for requirement in package.requires or []:
            if ";" not in requirement:  # Extras and other platforms.
                pending.append(re.match(r"[\w.-]+", requirement)[0])
        for file in package.files:
            if ".." not in file.parts and "__pycache__" not in file.parts:
                yield f"backend/site/{file.as_posix()}", package.locate_file(file).read_bytes()


def windows_python():
    """A relocatable Python without its installer, tests and GUI toolkit."""
    base = Path(sys.base_prefix)
    version = f"python{sys.version_info.major}{sys.version_info.minor}"
    unused = {"test", "idlelib", "tkinter", "turtledemo", "ensurepip", "venv", "site-packages", "__pycache__"}
    library = io.BytesIO()
    with zipfile.ZipFile(library, "w", zipfile.ZIP_DEFLATED) as archive:
        for file in sorted((base / "Lib").rglob("*.py")):
            name = file.relative_to(base / "Lib")
            if not unused.intersection(name.parts):
                archive.writestr(zipfile.ZipInfo(name.as_posix()), file.read_bytes(), zipfile.ZIP_DEFLATED)
    yield f"backend/python/{version}.zip", library.getvalue()
    # Fixes the module search path: no registry, environment or user packages.
    yield f"backend/python/{version}._pth", f"{version}.zip\nDLLs\n".encode()
    for file in [base / "python.exe", *base.glob("*.dll"), *(base / "DLLs").iterdir()]:
        if file.suffix in (".exe", ".dll", ".pyd") and not re.match(r"_?(tk|tcl|test|ctypes_test)", file.name):
            yield f"backend/python/{file.relative_to(base).as_posix()}", file.read_bytes()


def macos_python():
    """The interpreter, which Kestral's sandbox lets a backend run in place."""
    command = os.path.realpath(sys._base_executable)
    if not command.startswith(("/Library/Frameworks/", "/opt/homebrew/Cellar/", "/usr/local/Cellar/")):
        raise SystemExit(f"Use Python from python.org or Homebrew; the backend sandbox cannot read {command}")
    return command


files = {
    "backend/server.py": (root / "server.py").read_bytes(),
    "backend/extract.py": (root / "extract.py").read_bytes(),
    "backend/migrate.py": b'raise SystemExit("No document format transitions supported")\n',
    "ui/library.html": (root / "library.html").read_bytes(),
}
config = {"owner": owner, "tools": tools}
if sys.platform == "linux":
    authority, command = "unsandboxed", sys.executable
    config["trained"] = [str(model) for model in trained]
else:
    authority = "sandboxed"
    files.update(libraries())
    files.update({f"backend/ocr/{model.name}": model.read_bytes() for model in trained})
    if sys.platform == "win32":
        files.update(windows_python())
        command = "backend/python/python.exe"
    else:
        command = macos_python()
files["backend/config.json"] = json.dumps(config).encode()

shutil.rmtree(dest, ignore_errors=True)
assets = {}
for name, data in files.items():
    (dest / name).parent.mkdir(parents=True, exist_ok=True)
    (dest / name).write_bytes(data)
    assets[name] = "sha256-" + hashlib.sha256(data).hexdigest()

(dest / "app.json").write_text(json.dumps({
    "format_version": 1, "id": app, "version": "0.6.0", "display_name": "Documents",
    "description": f"Local document search for {owner}.", "license": "MIT", "min_host_version": "0.1.0-alpha.2",
    "manifest": {"capabilities": capabilities, "grant_requests": grants,
                 "artifact_types": [{"name": "document-evidence", "description": "Document operation receipt or evidence",
                                     "json_schema": {"type": "object"}}],
                 "config_declarations": [{
                     "name": "budgets", "title": "Document budgets",
                     "description": "Lower budgets for files, excerpts and search results. The maximums are fixed.",
                     "json_schema": {"type": "object", "additionalProperties": False,
                                     "required": ["max_file_kib", "chunk_chars", "excerpts"], "properties": {
                         "max_file_kib": {"type": "integer", "minimum": 1, "maximum": MAX_BYTES >> 10,
                                          "title": "Maximum file size (KiB)",
                                          "description": "Larger files are not read."},
                         "chunk_chars": {"type": "integer", "minimum": 200, "maximum": 1200,
                                         "title": "Excerpt length (characters)",
                                         "description": "Applies to the next preview."},
                         "excerpts": {"type": "integer", "minimum": 1, "maximum": 6,
                                      "title": "Excerpts per search",
                                      "description": "Applies to searches after the next indexing."},
                         "attached_chars": {"type": "integer", "minimum": 4000, "maximum": 24000, "default": 16000,
                                            "title": "Attached documents per message (characters)",
                                            "description": "Shorter documents are sent whole, longer ones as the best "
                                                           "passages. Lower it for a model with a small context."},
                         "embeddings_url": {"type": "string", "pattern": LOOPBACK, "title": "Embeddings server",
                                            "description": "Optional, Linux only. An OpenAI-compatible server on this "
                                                           "device, for example http://127.0.0.1:11434/v1. Attached "
                                                           "documents are then also searched by meaning."},
                         "embeddings_model": {"type": "string", "maxLength": 200, "title": "Embeddings model"}}},
                     "default": {"max_file_kib": 2048, "chunk_chars": 1200, "excerpts": 6}}],
                 "surfaces": [{"name": "library", "kind": "dashboard", "title": "Documents",
                               "description": "Review and manage document copies.", "intents": intents,
                               "ui": {"entry": "ui/library.html", "connect_src": []}}]},
    "consumer_grant_requests": consumers,
    "backend": {"kind": "mcp-stdio", "authority_mode": authority, "command": command,
                "args": ["-I", "-B", "backend/server.py"]},
    "data": {"kind": "versioned", "format_version": 1, "migration": {
        "protocol_version": 1, "command": command, "entry": "backend/migrate.py",
        "args": ["backend/migrate.py"], "transitions": []}},
    "integrity": {"algorithm": "sha256", "assets": assets},
}, indent=2))
