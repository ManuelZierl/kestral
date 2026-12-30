# Read Aloud

Adds **Read aloud** to Chat messages. The app sends the text of the message in
short parts to a speech server and returns the audio, which nothing keeps.

By default it uses [Piper](https://github.com/OHF-Voice/piper1-gpl) on the same
computer and picks an installed voice in the language of the message. It also
works with any server that offers the OpenAI-compatible `/audio/speech`, local or
remote. See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html#listen-to-a-message)
for the setup.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/read-aloud
```

It needs Node.js 22 on the Kestral host and runs unsandboxed, so the host must
allow unsafe native backends.

## Test

```sh
npm test
```

MIT licensed; see [LICENSE](LICENSE).
