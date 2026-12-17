"""Runs only inside the disposable parser sandbox; no paths from documents."""
import csv
import io
import json
import resource
import sys
import zipfile

resource.setrlimit(resource.RLIMIT_AS, (768 << 20, 768 << 20))
resource.setrlimit(resource.RLIMIT_CPU, (12, 12))

from PIL import Image
from defusedxml.ElementTree import fromstring

Image.MAX_IMAGE_PIXELS = 8_000_000


def ocr(image):
    import tesserocr
    with tesserocr.PyTessBaseAPI(path="/ocr", lang="eng") as api:
        api.SetImage(image.convert("RGB"))
        text = api.GetUTF8Text()
        if not text.strip():
            raise ValueError("No readable text (English OCR only; no visual reasoning)")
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
                yield f"paragraph {number}", "docx", "".join(t.text or "" for t in p.iter(ns + "t"))
            return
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
            yield "image 1", "ocr-eng", ocr(image)
    elif kind == "pdf":
        import pypdfium2 as pdf
        with pdf.PdfDocument(data) as document:
            if len(document) > pages:
                raise ValueError("PDF exceeds page budget")
            for i in range(len(document)):
                page = document[i]
                text = page.get_textpage().get_text_bounded()
                if text.strip():
                    yield f"page {i+1}", "pdf-text", text
                else:
                    if page.get_width() * page.get_height() * 4 > 8_000_000:
                        raise ValueError("PDF page exceeds raster budget")
                    yield f"page {i+1}", "ocr-eng", ocr(page.render(scale=2).to_pil())
                page.close()
    else:
        raise ValueError("Unsupported format")


try:
    chunks = []
    for location, method, text in extract(sys.argv[1], sys.stdin.buffer.read(), int(sys.argv[2])):
        for offset in range(0, len(text), 1200):
            part = text[offset:offset+1200].strip()
            if part:
                chunks.append([location, method, offset, part])
            if len(chunks) > 4096:
                raise ValueError("Too many chunks")
    if not chunks or sum(len(c[3]) for c in chunks) > 500000:
        raise ValueError("Empty document or extracted text exceeds 500,000 characters")
    print(json.dumps(chunks))
except Exception as error:
    print(str(error) if type(error) is ValueError else "Malformed or unsupported document", file=sys.stderr)
    sys.exit(1)
