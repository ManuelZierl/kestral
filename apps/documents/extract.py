"""Runs only inside an OS sandbox (see server.py); no paths from documents.

Streams one JSON line per chunk, then one per region that was not read, so the
library never buffers a whole extraction. A long PDF is read in several runs:
the last line then says at which page the next run starts.
"""
import csv
import io
import json
import os
import re
import sys
import threading
import time
import zipfile

MEMORY, CPU_SECONDS, OUTPUT = 768 << 20, 60, 128 << 20
PDF_RUN_SECONDS, TABLE_SECONDS = 8, 40  # CPU time after which a run stops by itself


def limit_windows():
    """A Job Object is to Windows what rlimits are to POSIX. Its handle is
    closed at once, so the process cannot lift its own limits again."""
    import ctypes
    from ctypes import wintypes

    class Limits(ctypes.Structure):  # JOBOBJECT_EXTENDED_LIMIT_INFORMATION
        _fields_ = [("process_time", ctypes.c_int64), ("job_time", ctypes.c_int64), ("flags", wintypes.DWORD),
                    ("minimum_set", ctypes.c_size_t), ("maximum_set", ctypes.c_size_t),
                    ("processes", wintypes.DWORD), ("affinity", ctypes.c_size_t),
                    ("priority", wintypes.DWORD), ("scheduling", wintypes.DWORD), ("io", ctypes.c_uint64 * 6),
                    ("process_memory", ctypes.c_size_t), ("job_memory", ctypes.c_size_t),
                    ("peak_process", ctypes.c_size_t), ("peak_job", ctypes.c_size_t)]

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateJobObjectW.restype = kernel.GetCurrentProcess.restype = wintypes.HANDLE
    kernel.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
    kernel.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    # PROCESS_TIME | ACTIVE_PROCESS | PROCESS_MEMORY; time counts 100 ns.
    limits = Limits(process_time=CPU_SECONDS * 10_000_000, flags=0x2 | 0x8 | 0x100, processes=1, process_memory=MEMORY)
    job = kernel.CreateJobObjectW(None, None)
    if (not job or not kernel.SetInformationJobObject(job, 9, ctypes.byref(limits), ctypes.sizeof(limits))
            or not kernel.AssignProcessToJobObject(job, kernel.GetCurrentProcess())):
        raise ctypes.WinError(ctypes.get_last_error())
    kernel.CloseHandle(job)


def watch_memory():
    """macOS enforces no memory limit, and its sandbox lets no other process
    look at this one, so the parser watches itself: its peak resident size, and
    its footprint, which also counts memory that macOS compressed."""
    import ctypes
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    task = ctypes.c_uint32.in_dll(system, "mach_task_self_")
    info, size = (ctypes.c_uint64 * 19)(), ctypes.c_uint32(38)  # task_vm_info up to phys_footprint
    while (resource.getrusage(resource.RUSAGE_SELF).ru_maxrss < MEMORY
           and system.task_info(task, 22, info, ctypes.byref(size)) == 0 and info[18] < MEMORY):
        time.sleep(0.05)
    os._exit(1)


if sys.platform == "win32":
    limit_windows()
else:
    import resource
    resource.setrlimit(resource.RLIMIT_CPU, (CPU_SECONDS, CPU_SECONDS))
    resource.setrlimit(resource.RLIMIT_FSIZE, (OUTPUT, OUTPUT))
    if sys.platform == "linux":
        resource.setrlimit(resource.RLIMIT_AS, (MEMORY, MEMORY))
    else:
        threading.Thread(target=watch_memory, daemon=True).start()

# Outside Linux the package carries its parser libraries and OCR model.
HERE = os.path.dirname(os.path.abspath(__file__))
if os.path.isdir(os.path.join(HERE, "site")):
    sys.path.insert(0, os.path.join(HERE, "site"))
OCR = "/ocr" if sys.platform == "linux" else os.path.join(HERE, "ocr")

from PIL import Image
from defusedxml.ElementTree import fromstring

Image.MAX_IMAGE_PIXELS = 8_000_000
MAX_BYTES = 32 << 20
MAX_CHUNKS = 40_000
MAX_ROWS = 100_000
LANGUAGES = "+".join(sorted((name.removesuffix(".traineddata") for name in os.listdir(OCR)), key=lambda name: name != "eng"))
OCR_ONLY = "OCR text only: figures, charts, photos and handwriting are not interpreted"
gaps = []


def gap(location, reason):
    if len(gaps) < 256:
        gaps.append(["gap", location, reason])
    elif len(gaps) == 256:
        gaps.append(["gap", "document", "More regions were not read; only the first 256 are listed"])


def ocr(image, location):
    import tesserocr
    with tesserocr.PyTessBaseAPI(path=OCR, lang=LANGUAGES) as api:
        api.SetImage(image.convert("RGB"))
        text = api.GetUTF8Text()
        if not text.strip():
            raise ValueError(f"No readable text (OCR for {LANGUAGES}; no visual reasoning)")
        gap(location, OCR_ONLY)
        return text


def office(data, kind):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        entries = archive.infolist()
        if len(entries) > 4096 or sum(item.file_size for item in entries) > 64 << 20:
            raise ValueError("Office expansion limit exceeded")
        if any(item.filename.lower().endswith(".bin") for item in entries):
            raise ValueError("Embedded binaries and macros are unsupported")
        if kind == "docx":
            text = archive.read("word/document.xml")
            if len(text) > 32 << 20:
                raise ValueError("This Word document is too large. Save it as a PDF")
            yield from word(fromstring(text))
            return
        if any(item.filename.startswith(("xl/drawings/", "xl/charts/", "xl/media/")) for item in entries):
            gap("workbook", "Charts, images or drawings not read; only cached cell values")
    from openpyxl import load_workbook
    book = load_workbook(io.BytesIO(data), read_only=True, data_only=True, keep_links=False)
    for sheet in book:
        yield from rows(sheet.iter_rows(values_only=True), sheet.title + " · ")


def word(document):
    ns = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"

    def content(element):
        return "".join(t.text or "" for t in element.iter(ns + "t"))

    places, number = {}, 0
    for table, element in enumerate(document.iter(ns + "tbl"), 1):
        for row, record in enumerate(element.iterfind(ns + "tr"), 1):
            places[record] = table, row
    inside, header = {}, {}
    for element in document.iter():
        if element in places and element not in inside:
            table, row = places[element]
            cells = [" ".join(filter(None, map(content, cell.iter(ns + "p")))) for cell in element.iterfind(ns + "tc")]
            location = f"table {table} · row {row}"
            yield location, "table", record_text(cells, header if row > 1 else {})
            header = labels(cells) if row == 1 else header
            # A nested table is part of its outer cell.
            inside.update(dict.fromkeys(element.iter(), location))
        elif element.tag == ns + "p":
            number += 1
            location = inside.get(element, f"paragraph {number}")
            if any(next(element.iter(ns + tag), None) is not None for tag in ("drawing", "pict", "object")):
                gap(location, "Embedded image or object not read")
            if element not in inside:
                yield location, "docx", content(element)


def labels(cells):
    """Column names: a first row of distinct texts, so a retrieved row stays
    readable without it."""
    names = {i: v.strip()[:60] for i, v in enumerate(cells, 1) if isinstance(v, str) and v.strip()}
    filled = sum(v is not None and v != "" for v in cells)
    text_only = len(names) == filled and not any(re.fullmatch(r"[\d\s.,:%€$£+-]+", name) for name in names.values())
    return names if text_only and len(set(names.values())) == len(names) > 1 else {}


def record_text(cells, header):
    return " | ".join(f"{header.get(i, i)}={v}" for i, v in enumerate(cells, 1) if v is not None and v != "")


def rows(records, prefix):
    header = {}
    for number, values in enumerate(records, 1):
        if number > MAX_ROWS or time.process_time() > TABLE_SECONDS:
            gap(f"{prefix}row {number}", "This row and all later ones were not read")
            return
        if len(values) > 256:
            gap(f"{prefix}row {number}", "Columns after 256 were not read")
            values = values[:256]
        yield f"{prefix}row {number}", "table", record_text(values, header)
        if number == 1:
            header = labels(values)


def decoded(data):
    """Office programs in Germany and elsewhere still save Windows-1252."""
    if data.startswith((b"\xff\xfe", b"\xfe\xff")):
        return data.decode("utf-16")
    try:
        return data.decode("utf-8-sig")
    except UnicodeDecodeError:
        return data.decode("cp1252")


def table(text):
    first = re.sub(r'"[^"]*"', "", text.split("\n", 1)[0])
    delimiter = max(",;\t|", key=first.count)
    return csv.reader(io.StringIO(text), delimiter=delimiter, strict=True)


def pdf_page(page, location):
    import pypdfium2 as pdf
    text = page.get_textpage().get_text_bounded().replace("\r\n", "\n")
    if text.strip():
        images = sum(1 for _ in page.get_objects(filter=[pdf.raw.FPDF_PAGEOBJ_IMAGE]))
        if images:
            gap(location, f"{images} image region(s) not read: the page has a text layer, so OCR was skipped")
        return "pdf-text", text
    if next(page.get_objects(), None) is None:
        return "pdf-text", ""  # A blank page.
    scale = min(2, (7_900_000 / (page.get_width() * page.get_height())) ** 0.5)
    return OCR_METHOD, ocr(page.render(scale=scale).to_pil(), location)


OCR_METHOD = "ocr-" + LANGUAGES
resume = None


def extract(kind, data, pages, start):
    global resume
    if kind in ("txt", "md"):
        for i, line in enumerate(decoded(data).splitlines(), 1):
            yield f"line {i}", "utf8", line
    elif kind == "csv":
        yield from rows(table(decoded(data)), "")
    elif kind in ("xlsx", "docx"):
        yield from office(data, kind)
    elif kind in ("jpeg", "jpg", "png"):
        with Image.open(io.BytesIO(data), formats=["JPEG", "PNG"]) as image:
            if image.width * image.height > 8_000_000 or getattr(image, "is_animated", False):
                raise ValueError("Oversized or animated image")
            yield "image 1", OCR_METHOD, ocr(image, "image 1")
    elif kind == "pdf":
        import pypdfium2 as pdf
        with pdf.PdfDocument(data) as document:
            if len(document) > pages:
                raise ValueError("PDF exceeds page budget")
            total = len(document)
            for i in range(start, total):
                location = f"page {i+1}"
                try:
                    page = document[i]
                    method, text = pdf_page(page, location)
                    page.close()
                except (ValueError, pdf.PdfiumError) as error:
                    if total == 1:
                        raise
                    gap(location, f"Page not read: {error}"[:300])
                else:
                    yield location, method, text
                if i + 1 < total and time.process_time() > PDF_RUN_SECONDS:
                    resume = i + 1, total
                    return
            resume = total, total
    else:
        raise ValueError("Unsupported format")


def parts(text, size):
    """Pieces of at most `size` characters that end between words if possible."""
    offset = 0
    while offset < len(text):
        end = offset + size
        if end < len(text):
            end = max((text.rfind(mark, offset + size // 2, end) + len(mark) for mark in ("\n", ". ", " ")
                       if text.rfind(mark, offset + size // 2, end) >= 0), default=end)
        yield offset, text[offset:end].strip()
        offset = end


try:
    kind, pages, size, start = sys.argv[1], *map(int, sys.argv[2:5])
    data = sys.stdin.buffer.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise ValueError("File exceeds 32 MiB")
    count = 0
    for location, method, text in extract(kind, data, pages, start):
        for offset, part in parts(text, size):
            count += bool(part)
            if part and count <= MAX_CHUNKS:
                print(json.dumps(["chunk", location, method, offset, part]))
        if count > MAX_CHUNKS:
            gap(location, "The text after this point was not read")
            resume = None
            break
    if not count and not (resume and (start or resume[0] < resume[1])):
        raise ValueError("No readable text" if gaps else "Empty document")
    for record in gaps:
        print(json.dumps(record))
    if resume:
        print(json.dumps(["pages", *resume]))
except Exception as error:
    print(str(error) if type(error) is ValueError else "Malformed or unsupported document", file=sys.stderr)
    sys.exit(1)
