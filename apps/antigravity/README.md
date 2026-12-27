# Antigravity (external CLI)

An agent engine that delegates a Chat task to the official Google Antigravity
CLI through its ACP interface. The CLI account, model, quota and native tools
apply. The package contains the absolute path of the CLI, so build it on the host
that runs it:

```sh
node build.mjs /absolute/path/to/agy
```

Then install `dist` through **Apps → Install an app**. See
[Agent workers](https://manuelzierl.github.io/kestral/agent-workers.html) for
setup, privacy and limits.

## Test

```sh
npm test
```

MIT licensed; see [LICENSE](LICENSE).
