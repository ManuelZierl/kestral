# Web Search

Answers questions from the web with their sources. It searches Wikipedia, Stack
Overflow, your own SearXNG instance or the Brave Search API, and reads the pages it
finds or that you name, PDFs included. Each research run, search and page read
needs approval by default.

See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html#optional-web-search)
for setup and limits.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/web-search
```

It needs Node.js 22 on the Kestral host and runs unsandboxed, so the host must
allow unsafe native backends.

## Build and test

`dist/backend/server.mjs` is the program and has no dependencies. The build adds
`pdf.mjs`, which reads PDFs with [unpdf](https://github.com/unjs/unpdf), and the
notices of the libraries in it.

```sh
npm ci
npm run build
npm test
```

MIT licensed; see [LICENSE](LICENSE).
