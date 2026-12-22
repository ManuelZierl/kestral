"""Runs only inside the disposable parser sandbox; no paths from documents.

Streams one JSON line per chunk, then one per region that needs vision and was
not read, so the library never buffers a whole extraction.
"""
import csv
import io
import json
import resource
import sys
import zipfile

resource.setrlimit(resource.RLIMIT_AS, (768 << 20, 768 << 20))
resource.setrlimit(resource.RLIMIT_CPU, (30, 30))
resource.setrlimit(resource.RLIMIT_FSIZE, (128 << 20, 128 << 20))

from PIL import Image
from defusedxml.ElementTree import fromstring

Image.MAX_IMAGE_PIXELS = 8_000_000
MAX_BYTES = 8 << 20
MAX_CHUNKS = 8192
OCR_ONLY = "OCR text only: figures, charts, photos and handwriting are not interpreted"
gaps = []


def gap(location, reason):
    if len(gaps) < 256:
        gaps.append(["gap", location, reason])
    elif len(gaps) == 256:
        gaps.append(["gap", "document", "More regions were not read; only the first 256 are listed"])


def ocr(image, location):
    import tesserocr
    with tesserocr.PyTessBaseAPI(path="/ocr", lang="eng") as api:
        api.SetImage(image.convert("RGB"))
        text = api.GetUTF8Text()
        if not text.strip():
            raise ValueError("No readable text (English OCR only; no visual reasoning)")
        gap(location, OCR_ONLY)
        return text


def office(data, kind):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        entries = archive.infolist()
        if len(entries) > 512 or sum(item.file_size for item in entries) > 16 << 20:
            raise ValueError("Office expansion limit exceeded")
        if any(item.filename.lower().endswith(".bin") for item in entries):
            raise ValueError("Embedded binaries and macros are unsupported")
        if kind == "docx":
            document = fromstring(archive.read("word/document.xml"))
            ns = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
            for number, p in enumerate(document.iter(ns + "p"), 1):
                if any(next(p.iter(ns + tag), None) is not None for tag in ("drawing", "pict", "object")):
                    gap(f"paragraph {number}", "Embedded image or object not read")
                yield f"paragraph {number}", "docx", "".join(t.text or "" for t in p.iter(ns + "t"))
            return
        if any(item.filename.startswith(("xl/drawings/", "xl/charts/", "xl/media/")) for item in entries):
            gap("workbook", "Charts, images or drawings not read; only cached cell values")
    from openpyxl import load_workbook
    book = load_workbook(io.BytesIO(data), read_only=True, data_only=True, keep_links=False)
    for sheet in book:
        if (sheet.max_column or 0) > 256 or (sheet.max_row or 0) > 20000:
            raise ValueError("Sheet dimensions exceed budget")
        yield from rows(sheet.iter_rows(values_only=True), sheet.title + " · ")


def rows(records, prefix):
    for number, values in enumerate(records, 1):
        if number > 20000 or len(values) > 256:
            raise ValueError("Table exceeds row or column budget")
        cells = [f"{i}={v}" for i, v in enumerate(values, 1) if v is not None and v != ""]
        yield f"{prefix}row {number}", "table", " | ".join(cells)


def extract(kind, data, pages):
    if kind in ("txt", "md"):
        for i, line in enumerate(data.decode("utf-8-sig").splitlines(), 1):
            yield f"line {i}", "utf8", line
    elif kind == "csv":
        yield from rows(csv.reader(io.StringIO(data.decode("utf-8-sig")), strict=True), "")
    elif kind in ("xlsx", "docx"):
        yield from office(data, kind)
    elif kind in ("jpeg", "jpg", "png"):
        with Image.open(io.BytesIO(data), formats=["JPEG", "PNG"]) as image:
            if image.width * image.height > 8_000_000 or getattr(image, "is_animated", False):
                raise ValueError("Oversized or animated image")
            yield "image 1", "ocr-eng", ocr(image, "image 1")
    elif kind == "pdf":
        import pypdfium2 as pdf
        with pdf.PdfDocument(data) as document:
            if len(document) > pages:
                raise ValueError("PDF exceeds page budget")
            for i in range(len(document)):
                page, location = document[i], f"page {i+1}"
                text = page.get_textpage().get_text_bounded()
                if text.strip():
                    images = sum(1 for _ in page.get_objects(filter=[pdf.raw.FPDF_PAGEOBJ_IMAGE]))
                    if images:
                        gap(location, f"{images} image region(s) not read: the page has a text layer, so OCR was skipped")
                    yield location, "pdf-text", text
                else:
                    if page.get_width() * page.get_height() * 4 > 8_000_000:
                        raise ValueError("PDF page exceeds raster budget")
                    yield location, "ocr-eng", ocr(page.render(scale=2).to_pil(), location)
                page.close()
    else:
        raise ValueError("Unsupported format")


try:
    kind, pages, size = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    data = sys.stdin.buffer.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise ValueError("File exceeds 8 MiB")
    count = 0
    for location, method, text in extract(kind, data, pages):
        for offset in range(0, len(text), size):
            part = text[offset:offset+size].strip()
            if part:
                count += 1
                if count > MAX_CHUNKS:
                    raise ValueError(f"More than {MAX_CHUNKS} chunks; use longer excerpts or split the file")
                print(json.dumps(["chunk", location, method, offset, part]))
    if not count:
        raise ValueError("Empty document")
    for record in gaps:
        print(json.dumps(record))
except Exception as error:
    print(str(error) if type(error) is ValueError else "Malformed or unsupported document", file=sys.stderr)
    sys.exit(1)
