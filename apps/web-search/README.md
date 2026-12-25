# Web Search

Searches Wikipedia, Stack Overflow, your own SearXNG instance or the Brave Search
API and reads the text of a page that a search returned. Each search and page read needs approval by
default.

See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html#optional-web-search)
for setup and limits.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/web-search
```

It needs Node.js 22 on the Kestral host and runs unsandboxed, so the host must
allow unsafe native backends.

## Test

```sh
npm test
```

MIT licensed; see [LICENSE](LICENSE).
