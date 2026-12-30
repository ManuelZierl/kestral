"""Measure reading and retrieval of one long document, without a language model.

Usage: python measure.py QUESTIONS.json [--budget 16000] [--limit 500] [--embeddings URL MODEL] [--plain]

QUESTIONS.json: {"passages": [text, ...], "questions": [{"question": text, "passage": index}, ...]}
Each passage becomes one page of a PDF. A question counts as answered when its
page is among the passages that Chat would send to the model.
"""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import sys
import textwrap
import time

from reportlab.pdfgen.canvas import Canvas

import fixtures

backend = Path(__file__).with_name("dist").joinpath("backend").resolve()
sys.path.insert(0, str(backend))
sys.dont_write_bytecode = True
import server


def pdf(passages):
    def write(data):
        canvas = Canvas(data)
        for passage in passages:
            canvas.setFont("Helvetica", 9)
            lines = [line for part in passage.splitlines() for line in textwrap.wrap(part, 110)]
            for row, line in enumerate(lines[:75]):
                canvas.drawString(30, 810 - 10.5 * row, line.encode("cp1252", "replace").decode("cp1252"))
            canvas.showPage()
        canvas.save()
    return fixtures.saved(write)


options = argparse.ArgumentParser()
options.add_argument("questions")
options.add_argument("--budget", type=int, nargs="+", default=[4000, 16000])
options.add_argument("--limit", type=int, default=500)
options.add_argument("--embeddings", nargs=2)
options.add_argument("--plain", action="store_true", help="search whole words only, as version 0.5 did")
options = options.parse_args()

data = json.loads(Path(options.questions).read_text(encoding="utf-8"))
if options.plain:
    server.stem = lambda word: "\0"  # Occurs in no term.
owner = json.loads((backend / "config.json").read_text())["owner"]
library = server.Library(":memory:", owner, json.loads((backend / "config.json").read_text()).get("trained"))
config = dict(zip(("embeddings_url", "embeddings_model"), options.embeddings or ()))
content = pdf(data["passages"])
started, offset = time.monotonic(), 0
while True:
    part = content[offset:offset + (6 << 20)]
    answer = library.call("document.add", {
        "namespace": owner, "document_id": "d", "name": "long.pdf", "format": "pdf",
        "file": hashlib.sha256(content).hexdigest(), "offset_bytes": offset, "_kestral": {
            "caller": owner, "file": {"size_bytes": len(content), "content_base64": base64.b64encode(part).decode()}}}, config)
    if answer["status"] == "ready":
        break
    offset += len(part)
print(f"{answer['size']} pages, {len(content) >> 10} KiB, read in {time.monotonic() - started:.1f} s")
asked = data["questions"][:options.limit]
for budget in options.budget:
    found, started = 0, time.monotonic()
    for entry in asked:
        result = library.call("document.excerpts", {
            "namespace": owner, "document_ids": ["d"], "query": entry["question"], "recent": "", "max_chars": 24000,
            "_kestral": {"caller": owner}}, {"attached_chars": budget, **config})
        found += f"long.pdf, page {entry['passage'] + 1}" in {excerpt["source"] for excerpt in result["excerpts"]}
    seconds = (time.monotonic() - started) / len(asked)
    print(f"{budget} characters: right page for {found} of {len(asked)} questions ({found / len(asked):.1%}), {seconds * 1000:.0f} ms each")
