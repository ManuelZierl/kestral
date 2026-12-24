# Documents qualification

Follow [Search local documents](https://manuelzierl.github.io/kestral/user-guide.html#search-local-documents)
on the Linux host. The generated `dist` is machine-specific. Do not redistribute
it or move the dedicated Python environment and English OCR model.

After building, install the fixture generators into that environment. The tests
also need the system DejaVu Sans font.

```sh
envdir="$HOME/.kestral-documents"
"$envdir/bin/python" -m pip install --only-binary=:all: python-docx==1.2.0 reportlab==5.1.3
"$envdir/bin/python" test.py
cargo test --locked -p host --test packaged_app_lifecycle -- --ignored --exact documents_preview_and_index_through_packaged_surface
```

The Python suite uses actual offline OCR, mixed-page PDFs, spreadsheet and
word-processing fixtures, multi-part uploads and unread-region reports.
`node --test library.test.mjs` covers the surface's parts, budgets and
cancellation. The Rust test, which CI runs on Ubuntu 24.04, installs the
generated package and submits stage, preview, index and remove surface actions.
None of them test the picker, webview, model answers or citation accuracy.
