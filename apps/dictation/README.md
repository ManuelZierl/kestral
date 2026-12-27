# Local Dictation

Turns a recording from Chat into text through a Whisper-compatible speech server
on the same host. Audio never leaves that host through this app. For a server at
another loopback address, rebuild before installing:

```sh
node build.mjs --endpoint http://127.0.0.1:9000/inference
```

See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html) for
setup and limits.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/dictation
```

It needs Node.js 22 on the Kestral host and runs unsandboxed, so the host must
allow unsafe native backends.

## Test

```sh
npm test
```

MIT licensed; see [LICENSE](LICENSE).
