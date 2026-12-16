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
cargo test --locked -p host --test packaged_app_lifecycle -- documents_preview --ignored
```

The Python suite uses actual offline OCR, mixed-page PDFs, spreadsheet and
word-processing fixtures. The Rust test installs the generated package and
submits surface actions with a synthetic file read result. It does not test
the picker, webview, model answers or citation accuracy.
