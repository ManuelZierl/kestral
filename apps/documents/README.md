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
word-processing fixtures, large files, unread-region reports and the
parser's resource limits. On Windows and macOS it parses its own synthetic
files outside Kestral's sandbox. `node --test library.test.mjs` covers the
surface's file list, budgets, cancellation and that each click asks for one action. The Rust test, which CI
runs on Ubuntu 24.04, Windows and macOS, installs the generated package and
submits preview, index and remove surface actions for a text PDF, a
scanned PDF, an image, a DOCX and a spreadsheet; on Windows and macOS the parser
then runs inside Kestral's backend sandbox. None of them test the browser's file
dialog, a desktop webview or model answers.

## Attached documents

`measure.py` builds one long PDF from a question set and checks whether the page
that answers a question is among the passages Chat would send to the model. It
uses no language model. On 30 December 2026, with 4,000 and 16,000 characters
(the default) of text for each question:

| Question set | Pages | Word search | With embeddings |
|---|---|---|---|
| GermanQuAD, 474 questions | 474 | 92.0 % / 97.3 % | 94.3 % / 99.8 % |
| SQuAD, 500 questions | 2,067 | 92.0 % / 97.6 % | 85.6 % / 98.4 % |

The embeddings came from `paraphrase-multilingual-MiniLM-L12-v2`. They cost
21 and 55 seconds when the document is attached on four CPU cores, against less
than a second for word search, and 24 to 48 ms for each question. At a small
budget they can push out exact matches, so word search is the default.

Twelve synthetic German scans, slightly rotated, blurred and compressed: with the
English model alone 87.2 % of the words were right and none of the 188 words with
umlauts; with the English and German models 96.3 % and 181 of 188.

The pages are clean paragraphs. Tables, columns, handwriting and real scans were
not measured.

`npm run qualify:provider -- qualify/documents.spec.ts` in `host/` attaches the
fixtures in the real Chat page and asks a real model; see
[Contributing](https://manuelzierl.github.io/kestral/contributing.html).

## Answers from a real model

`qualify.py` starts the host's own startup path, installs the package, shares the
five fixtures as a folder, reads them through the File Broker, indexes
them, grants Chat the search, and asks nine questions in new Chat threads. It
approves every prompt itself. It needs an OpenAI-compatible endpoint for a model
that can call tools:

```sh
"$envdir/bin/python" build.py chat "$envdir/eng.traineddata" "$envdir/deu.traineddata"
"$envdir/bin/python" qualify.py http://127.0.0.1:8080/v1 MODEL answers.json
```

`answers.json` holds the system prompt, the offered tools, every search, the
returned excerpts and the answers. The **Qualify Documents with a real model**
workflow does the same with two pinned local models.

### Results of 22 December 2026

Qwen3.5 2B and 4B (Q4_K_M, text only, reasoning off, temperature 0) ran on
llama.cpp b13611 on a four-core GitHub runner. Each question ran once, without
an agent engine installed.

| Question about | 2B | 4B |
|---|---|---|
| Table value on a text PDF page | 702, cited | 702, cited |
| Date in a text PDF | 14 March 2025, cited | 14 March 2025, cited |
| Total and due date on a scanned PDF | 1318.50 EUR, 30 June 2026, cited | the same, cited |
| Value on an image | 16 bar, cited | 16 bar, cited |
| Two cells of a DOCX table row | 45 minutes, 310 euro, cited | the same, cited |
| Spreadsheet cell | 412, cited | 412, cited |
| Comparing two spreadsheet cells | 4 is below 25, **no source named** | 4 is below 25, cited |
| Amount in a picture that Documents reports as unread | **no answer**: searched nine times and hit Chat's limit of ten steps | said that the image on page 3 was not read, without the file name; invented nothing |
| A fact that is in no document | said so | said so |

"Cited" means that the answer names the right file and page, image, table row or
sheet row. Every turn searched, and every search with an answer in the library
found the right excerpt.

These results follow two rounds of fixes to what the model is told. In the first
run, 2B had every fact right but named the right file in only three of eight
answers, once misquoted the invoice number, and timed out on the picture
question because that model server was too slow. Each excerpt then got a ready
citation, and the search result now asks for it plainly. In the round between
them, both models answered all nine questions correctly, 2B naming the file in
five answers and 4B in four. The last change also made 2B loop on the picture
question, which it had answered before. Searches of more than 16 words, which
used to be refused, now work.

This is a small sample of short, clean documents with one run per question. It
shows that the path works, not how often a model errs.
