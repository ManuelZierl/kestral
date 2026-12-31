# Push Notifications

Tells you how Kestral routines went while Kestral is closed: in the browsers you
choose (Web Push), in the [ntfy](https://ntfy.sh) app, or through a webhook.

A message says that a routine finished, did not finish or needs approval, and
links to that run. It contains no inputs or results. You approve in Kestral, never
in the notification.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/notifications
```

Then open **Routines → Notifications**. The
[guide](https://manuelzierl.github.io/kestral/permissions-and-files.html#notifications-from-routines)
covers phones, HTTPS and ntfy.

It needs Node.js 22 on the Kestral host and runs unsandboxed, because it has to
reach the push services. The host must allow unsafe native backends.

## What leaves your computer

- **Browsers**: the push service of the browser's vendor, for example Google,
  Mozilla or Apple, receives an encrypted message. It sees your host's network
  address, which browser is meant, the time and the size, but not the text.
- **ntfy or webhook**: that server receives the text and, if you set your Kestral
  address, the link.

The app keeps its signing key and the browsers' addresses in its data directory,
readable only by the account that runs Kestral.

## Build and test

```sh
npm ci
npm run build
npm test
```

MIT licensed; see [LICENSE](LICENSE). `dist/backend/THIRD-PARTY-NOTICES.txt` lists
the bundled library.
