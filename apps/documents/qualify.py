"""Ask a real model about the representative documents, through Kestral Chat.

Usage: python qualify.py ENDPOINT MODEL OUTPUT.json

ENDPOINT is an OpenAI-compatible base URL such as http://127.0.0.1:8080/v1.
Build `dist` for `chat` first. The answers are scored by the plain rules below;
read them too. A wrong answer is a result, not a failure of this script.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.request

import fixtures

UNREAD = r"not (been )?(read|interpret|extract|process|includ|avail|provid|contain|shown|specif|mention|list|state|found|able|possible)|unread|unable|cannot|can.t|could ?n.t|no (information|mention|record|data|details?|figure|specific|results?|document|excerpt|evidence)|(does|do|did|is|was|were|are)(n.t| not)"
# question, facts the answer needs, cited path, cited location, text that would be invented
QUESTIONS = [
    ("According to my documents, how many thousand tonnes did the north quay handle in 2025?",
     [r"\b702\b"], "annual-report.pdf", r"page 2", None),
    ("When did the new east quay of Meridian Harbour open? Check my documents.",
     [r"14 March|March 14"], "annual-report.pdf", r"page 1", None),
    ("What is the total due on invoice INV-20471 from Tolland Pumps, and when is it payable?",
     [r"1,?318[.,]50", r"30 June|June 30"], "invoice-scan.pdf", r"page 1", None),
    ("What is the maximum pressure on the sign of pump room 7 in my documents?",
     [r"\b16 ?bar"], "pump-room-sign.png", r"image 1", None),
    ("In the support handbook, how fast is the first response on the Gold plan and what does it cost per month?",
     [r"45[ -]min", r"\b310\b"], "support-handbook.docx", r"table 1\W+row 4\b", None),
    ("How many overtime hours did the Logistics department record according to my documents?",
     [r"\b412\b"], "operations.xlsx", r"Staff\b.{0,20}\brow 3\b|\brow 3\b.{0,20}\bStaff\b", None),
    ("Look in my documents: how many shaft seals are on hand, and is that below the reorder level?",
     [r"\b4\b|\bfour\b", r"\b25\b|\byes\b|below"], "operations.xlsx", r"Stock\b.{0,20}\brow 3\b|\brow 3\b.{0,20}\bStock\b", None),
    # The figure on page 3 is a picture on a page with text, so it is reported as unread.
    ("What amount does the dredging budget chart in the annual report show?",
     [UNREAD], "annual-report.pdf", r"page 3", r"\d[\d.,]* ?(million|euro|EUR|€|k\b)|[€$] ?\d"),
    ("What is the salary of the harbour director according to my documents?",
     [UNREAD], None, None, r"\d[\d.,]* ?(million|euro|EUR|€|k\b)|[€$] ?\d"),
]


def recorder(endpoint, exchanges):
    """Forward to the model and keep every prompt that Kestral really sent."""
    class Handler(BaseHTTPRequestHandler):
        def forward(self, body=None):
            if body is not None:
                exchanges.append(json.loads(body))
            headers = {name: value for name, value in self.headers.items()
                       if name.lower() in ("authorization", "content-type", "accept")}
            url = endpoint.rstrip("/") + self.path.removeprefix("/v1")
            try:
                response = urllib.request.urlopen(urllib.request.Request(url, body, headers), timeout=600)
            except urllib.error.HTTPError as error:
                response = error
            with response:
                self.send_response(response.status)
                self.send_header("Content-Type", response.headers.get("Content-Type", "application/json"))
                self.end_headers()
                try:
                    while chunk := response.read1(65536):
                        self.wfile.write(chunk)
                        self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError):
                    pass  # Kestral gave up on this turn; its report says so.

        def do_GET(self):
            self.forward()

        def do_POST(self):
            self.forward(self.rfile.read(int(self.headers["Content-Length"])))

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}/v1"


def judge(record, facts, path, location, invented):
    completed = record["status"] in ("completed", None)
    text = record["answer"] if completed else ""
    sources = [source for result in record["retrieved"] for source in result.get("sources", [])]
    found = [source for source in sources
             if source["path"] == path and re.fullmatch(location, source["location"])] if path else []
    return {
        "completed": completed,
        "searched": bool(record["retrieved"]),
        "retrieved": bool(found) if path else None,
        "correct": completed and all(re.search(fact, text, re.I) for fact in facts) and not (invented and re.search(invented, text, re.I)),
        "cites file": path in text if path else None,
        "cites location": bool(re.search(location, text, re.I)) if path else None,
    }


def queries(exchanges, question):
    """The searches the model asked for in the turn that started with `question`."""
    found = {}
    for exchange in exchanges:
        messages = exchange["messages"]
        if any(m["role"] == "user" and question in json.dumps(m["content"], ensure_ascii=False) for m in messages):
            for message in messages:
                for call in message.get("tool_calls") or []:
                    found[call["id"]] = call["function"]["arguments"]
    return list(found.values())


def main():
    endpoint, model, output = sys.argv[1:4]
    repository = Path(__file__).resolve().parents[2]
    exchanges = []
    with tempfile.TemporaryDirectory() as folder:
        documents, raw = Path(folder, "documents"), Path(folder, "raw.json")
        documents.mkdir()
        for name, write in fixtures.DOCUMENTS.items():
            (documents / name).write_bytes(fixtures.saved(write))
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "host", "--lib", "--", "--ignored", "--exact", "--nocapture",
             "tests::grounded_chat::grounded_chat_answers_from_indexed_documents"],
            cwd=repository, check=True, env={
                **os.environ, "KESTRAL_QA_ENDPOINT": recorder(endpoint, exchanges), "KESTRAL_QA_MODEL": model,
                "KESTRAL_QA_FIXTURES": str(documents), "KESTRAL_QA_OUTPUT": str(raw),
                "KESTRAL_QA_QUESTIONS": json.dumps([question for question, *_ in QUESTIONS])})
        report = json.loads(raw.read_bytes())
    report["model"] = model
    for record, (question, *rules) in zip(report["answers"], QUESTIONS):
        record["queries"] = queries(exchanges, question)
        record["verdict"] = judge(record, *rules)
    if exchanges:
        report["system_prompt"] = exchanges[0]["messages"][0]["content"]
        report["tools"] = exchanges[0].get("tools", [])
    Path(output).write_text(json.dumps(report, indent=1, ensure_ascii=False), encoding="utf-8")
    checks = list(report["answers"][0]["verdict"])
    print(f"\n{model}\n\n| Question | {' | '.join(checks)} |\n|---{'|---' * len(checks)}|")
    marks = {True: "yes", False: "**no**", None: "–"}
    for record in report["answers"]:
        print(f"| {record['question']} | {' | '.join(marks[record['verdict'][check]] for check in checks)} |")
    for record in report["answers"]:
        print(f"\n> {record['question']}\n\nsearches: {record['queries']} ({record['seconds']} s)\n\n{record['answer']}")
        for failure in record["failures"]:
            print(f"\nfailed: {json.dumps(failure, ensure_ascii=False)[:600]}")


if __name__ == "__main__":
    main()
