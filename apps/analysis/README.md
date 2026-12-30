# Analysis

Calculates with the files attached to a chat and creates new ones: charts (SVG),
spreadsheets (XLSX), PDF documents, CSV, Markdown, text and ZIP archives. The
model writes a small JavaScript program, the app runs it, and Chat shows the files
below the reply.

See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html#optional-analysis-and-files)
for setup and limits.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/analysis
```

## How a program runs

`dist/backend/server.mjs` is an MCP server in Kestral's backend sandbox: no
network, no access to the owner's files, no other programs. It starts a worker for
each program, which runs it in [QuickJS](https://bellard.org/quickjs/) compiled to
WebAssembly. A program sees only the files of its call and these functions:

| Function | Purpose |
|---|---|
| `files` | Names of the files of this call |
| `readTable(name, options)` | Rows of a CSV, TSV or spreadsheet file, with typed values |
| `readText(name)`, `readBytes(name)`, `sheetNames(name)` | Other content |
| `chart(spec)` | SVG of a [Vega-Lite](https://vega.github.io/vega-lite/) specification |
| `save(name, data)` | Create a file; the extension decides the format |
| `console.log(…)` | Text the model gets back |

A run ends at its time or memory limit (30 seconds and 512 MiB by default), with
or when its files exceed 20 or 5 MiB together. Dates are in UTC. Apart from the
current time, the same program and files give the same result, `Math.random`
included. The artifact keeps the program, the names and checksums of its input,
the engine and the duration.

## Build and test

```sh
npm ci
npm run build
npm test
```

The build is reproducible and fails when a bundled library has no license text.
The tests run real programs in the built server: charts, spreadsheets, documents
and archives, number formats, attempts to leave the sandbox, every limit,
cancellation and wrong input.

MIT licensed; see [LICENSE](LICENSE). The libraries in `dist` keep their own
licenses, listed in `dist/backend/THIRD-PARTY-NOTICES.txt`.
