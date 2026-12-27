# Scoped Memory

Local full-text recall of artifact copies that you approve one by one. Each Chat
identity has its own namespace; shared namespaces accept released summaries only.

See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html#scoped-memory)
for setup and permissions.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/scoped-memory
```

It needs Node.js 22.13 or newer on the Kestral host and runs unsandboxed, so the host must
allow unsafe native backends.

## Test

```sh
npm test
```

MIT licensed; see [LICENSE](LICENSE).
