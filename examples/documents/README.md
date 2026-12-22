# Documents qualification

Follow [Search local documents](https://manuelzierl.github.io/kestral/user-guide.html#search-local-documents)
to build the package. The generated `dist` is machine-specific. Do not
redistribute it or move the dedicated Python environment.

After building, install the fixture generators into that environment
(`Scripts\python.exe` instead of `bin/python` on Windows):

```sh
envdir="$HOME/.kestral-documents"
"$envdir/bin/python" -m pip install --only-binary=:all: python-docx==1.2.0 reportlab==5.1.3
"$envdir/bin/python" test.py
"$envdir/bin/python" fixtures.py /tmp/kestral-documents
KESTRAL_DOCUMENTS_FIXTURES=/tmp/kestral-documents cargo test --locked -p host --test packaged_app_lifecycle -- --ignored --exact documents_preview_and_index_through_packaged_surface
```

The Python suite uses actual offline OCR, mixed-page PDFs, spreadsheet and
word-processing fixtures, multi-part uploads, unread-region reports and the
parser's resource limits. On Windows and macOS it parses its own synthetic
files outside Kestral's sandbox. `node --test library.test.mjs` covers the
surface's parts, ranged reads, budgets and cancellation. The Rust test, which CI
runs on Ubuntu 24.04, Windows and macOS, installs the generated package and
submits stage, preview, index and remove surface actions for a text PDF, a
scanned PDF, an image, a DOCX and a spreadsheet; on Windows and macOS the parser
then runs inside Kestral's backend sandbox. None of them test the picker, webview
or model answers.

## Answers from a real model

`qualify.py` starts the host's own startup path, installs the package, shares the
five fixtures as a folder, reads them in ranges through the File Broker, indexes
them, grants Chat the search, and asks nine questions in new Chat threads. It
approves every prompt itself. It needs an OpenAI-compatible endpoint for a model
that can call tools:

```sh
"$envdir/bin/python" build.py chat "$envdir/eng.traineddata"
"$envdir/bin/python" qualify.py http://127.0.0.1:8080/v1 MODEL answers.json
```

`answers.json` holds the system prompt, the offered tools, every search, the
returned excerpts and the answers. The **Qualify Documents with a real model**
workflow does the same with two pinned local models.
