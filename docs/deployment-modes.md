---
title: Deployment modes
layout: default
parent: Operations
nav_order: 1
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Deployment modes
{: .no_toc }

1. TOC
{:toc}

Kestral supports two deployment shapes. Both use the same kernel, apps, grants,
Runs, artifacts, and action path.

## Desktop mode

```text
Tauri shell + local Kestral runtime
```

The native desktop application keeps the Svelte UI, host, data, app backends,
provider worker, MCP connections, and filesystem access on one Windows or Linux
machine. The UI calls the in-process host through Tauri IPC. Desktop mode opens
no host HTTP API.

## Split mode

```text
Ubuntu Kestral backend + browser-based trusted owner client
```

The backend-only `host-server` owns the kernel, apps, data, filesystem access,
model-provider and agent workers, MCP connections, grants, Runs, artifacts, and
secrets. The separately served static Svelte frontend is presentation and
trusted approval UI. It cannot access files on the browser's machine; File
Broker resources and app filesystem work refer to the Ubuntu backend.

Split mode is intended for **one owner on multiple devices**, not multiple
users or tenant isolation. A browser connected this way is a paired trusted
owner console. Its approval UI participates in host trusted chrome and must be
controlled by the same owner as the backend.

{: .warning }
An authenticated browser session authorizes the complete remote owner command
surface, including app installation, grants, publisher trust, profile deletion,
secret writes, approvals, and gateway administration. The passkey login is an
owner/root login, not app or integration authority. Expose selected capabilities
through an MCP export profile instead.

For a LAN browser that connects **without an SSH tunnel**, start with the
[secure LAN access guide]({{ internal_link_prefix }}{% link lan-access.md %}).
It compares certificate and private-network options and includes the firewall,
origin, pairing, and second-device verification steps. Do not expose the owner
console directly or use a non-loopback HTTP bind.

## Run an Ubuntu backend

The release server archive contains `host-server`, `LICENSE`,
`THIRD-PARTY-NOTICES.txt`, and the complete `provider-worker/` resource tree
with its pinned Node runtime. Extract it under an unprivileged account. The
server binary is not fully static: Ubuntu must provide its normal glibc,
OpenSSL, and D-Bus runtime libraries. Linux provider credentials additionally
require an available, unlocked Secret Service. GTK/WebKit development packages
are required to build the shared host crate from source, but the backend-only
release binary does not link them at runtime. CI checks that no dynamic library
is missing on the Ubuntu 22.04 build runner. The archive includes this page as
`DEPLOYMENT.md`.

```sh
tar -xzf kestral-0.1.0-alpha.2-linux-x86_64-server.tar.gz
cd Kestral-0.1.0-alpha.2-linux-x86_64-server
export HOST_REMOTE_BIND="127.0.0.1:4310"
export HOST_REMOTE_ORIGIN="https://kestral.example"
export HOST_RESOURCE_DIR="$PWD"
export KESTRAL_DATA_DIR="$HOME/.local/share/kestral-alpha"
./host-server
```

This foreground process ends with your SSH session. For a backend that keeps
running, use the systemd unit in the
[secure LAN access guide]({{ internal_link_prefix }}{% link lan-access.md %}#3-run-the-backend-on-loopback)
with your own origin.

`HOST_RESOURCE_DIR` lets the backend locate the packaged Node runtime and
provider worker. When `KESTRAL_WORKER_RESOURCE_DIR` is unset, the backend uses
the same resource root for provider and external agent workers.
`HOST_REMOTE_ORIGIN` is both the exact allowed
browser origin and the WebAuthn origin, so changing its hostname after pairing
invalidates the configured passkey boundary.

In an SSH session under the same account and with the same profile/data-dir
selection, create a one-time pairing code:

```sh
./host-server owner pair
```

The code is valid for ten minutes, stored on disk only as a SHA-256 digest, and
consumed when one registration ceremony starts. Run the command again to pair
another browser or recover with a new passkey. It can run while `host-server` is
serving.

If a passkey is lost or compromised, stop `host-server` and revoke every owner
passkey from an SSH session before pairing again:

```sh
./host-server owner reset --confirm
```

The command refuses to run while the selected profile is locked by a backend.
It deliberately resets all passkeys rather than pretending to identify a lost
authenticator from its friendly browser label.

Source checkouts can run the same backend with:

```sh
export HOST_REMOTE_ORIGIN="http://localhost:1420"
export KESTRAL_DATA_DIR="$PWD/.host-data"
cargo run -p host --bin host-server
```

Create a source-build pairing code with the same environment in another shell:

```sh
cargo run -p host --bin host-server -- owner pair
```

## Serve the browser client

Extract `kestral-browser-client-0.1.0-alpha.2.zip` to a static web root. The
recommended deployment serves the client and proxies `/api/` from one HTTPS
origin. For example, an equivalent Caddy configuration is:

```text
kestral.example {
  header {
    Strict-Transport-Security "max-age=31536000"
    X-Content-Type-Options "nosniff"
    Referrer-Policy "no-referrer"
    Permissions-Policy "camera=(), microphone=(self), geolocation=(), payment=()"
  }
  handle /api/* {
    reverse_proxy 127.0.0.1:4310
  }
  handle {
    header {
      Content-Security-Policy "default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; frame-src 'self'; form-action 'none'; img-src 'self' data:; media-src blob:; font-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'"
      X-Frame-Options "DENY"
    }
    root * /home/kestral/browser-client
    try_files {path} /index.html
    file_server
  }
}
```

Keep the shell-only CSP and `X-Frame-Options` inside the static-client handler,
not on `/api/*`. Custom app documents are returned under
`/api/surfaces/<opaque-token>` with a stricter app-specific response CSP and
must be frameable by that same trusted origin. A proxy that appends the shell
CSP or `X-Frame-Options: DENY` to those responses will stop every custom app
surface from starting.

The published `v0.1.0-alpha.1` client starts from an inline script, so this
policy leaves its page blank. For that release only, use the
[documented exceptions]({{ internal_link_prefix }}{% link lan-access.md %}#exceptions-for-the-published-v010-alpha1).
Later clients contain no inline script.

`microphone=(self)` lets the optional Chat dictation request the microphone on
the Kestral origin only; the browser still asks before any capture. Custom app
frames have an opaque sandboxed origin and an empty `allow` attribute, so they
receive no microphone access. If you do not use dictation, `microphone=()`
blocks capture for the whole origin, and **Dictate** reports that microphone
permission was denied.

The generic released browser-client ZIP has no hard-coded backend address.
On first connection, **Host URL** defaults to the browser page origin. This
works with the `/api/` proxy above, but not with a plain static file server.
For separately served clients, enter the reachable **backend** origin instead;
Kestral does not guess a port or probe other addresses.

Open `https://kestral.example` and use that same URL as **Host URL**. Pair the
first browser with the SSH-generated code, then use **Sign in with passkey** on
later visits. `HOST_REMOTE_ORIGIN` must exactly match the browser origin,
including scheme and port. The Host URL is kept in `sessionStorage`; no owner
credential is readable by frontend JavaScript. Authentication uses an opaque
`HttpOnly`, `SameSite=Strict` cookie, with `Secure` required for HTTPS. Sessions
expire after 30 minutes idle or 12 hours absolute, are revoked by **Sign out**,
and do not survive a backend restart.

The example policy deliberately permits API connections only to the same
origin. If the browser client and backend use different origins, add only the
exact HTTPS backend origin to `connect-src` and test Custom Surfaces before
deployment. Do not replace it with a wildcard. HSTS is appropriate only when
the hostname is served exclusively over HTTPS.

## Single-tunnel split development

Development uses one browser-facing origin while retaining Vite hot-module
reload. One supervised command builds and starts `host-server` on Ubuntu
loopback port `4310`, serves the Svelte frontend and HMR on loopback port
`1420`, and proxies `/api` internally. The browser never connects to `4310`,
and the backend remains the sole owner of files, configuration, secrets, apps,
workers, MCP connections, grants, and Runs.

Install frontend dependencies once, then start both development processes:

```sh
cd host
npm install
npm run dev:split
```

The launcher uses `$HOME/.local/share/kestral-split-dev` as its data directory
and stops both processes when either fails or when you press `Ctrl+C`. On the
first launch, request a pairing code as part of startup:

```sh
npm run dev:split -- --pair
```

Pre-publication builds read only their current development-data shape. To start
with a completely empty split-development profile, stop the running launcher
and use:

```sh
npm run dev:split -- --clean
```

`--clean` irreversibly deletes the selected data directory, including apps,
configuration, secrets, chats, artifacts, Runs, and owner credentials. It also
clears Kestral's browser-local theme, custom color profiles, sidebar layout,
active-thread selection, and pending-send recovery state for that development
origin. It then prints a new owner pairing code before startup. This option
exists only on the split-development launcher; it is not available on production host binaries.
When combined with `--data-dir`, only that resolved custom directory is
deleted. The launcher refuses filesystem roots, the home or repository root,
and linked directory targets.

From the client machine, forward only the Vite/gateway port:

```sh
ssh -N -L 1420:127.0.0.1:1420 user@ubuntu-host
```

Open `http://localhost:1420`. The **Host URL** defaults to that same origin;
do not enter port `4310`. WebAuthn requires the `localhost` hostname rather
than its numeric `127.0.0.1` address. If Zed initially opens the forwarded port
as `http://127.0.0.1:1420`, the development gateway redirects the browser to
the canonical `localhost` origin before loading Kestral. A remote Zed project
can provide the tunnel without a separate SSH command:

```json
"port_forwards": [
  {
    "local_port": 1420,
    "remote_port": 1420
  }
]
```

The Vite HMR WebSocket also uses forwarded port `1420`, so frontend edits reload
without a second tunnel. If the browser runs directly on the Ubuntu machine,
omit SSH and open the same URL.

Use launcher options only when the defaults conflict with another project:

```sh
npm run dev:split -- --frontend-port 8000 --backend-port 4311
npm run dev:split -- --data-dir "$HOME/.local/share/another-kestral-dev"
npm run dev:split -- --data-dir "$HOME/.local/share/another-kestral-dev" --clean
npm run dev:split -- --help
```

The frontend port must match the forwarded local and remote port. The origin
must be the exact plain-HTTP loopback origin opened by the browser. Equivalent
persistent overrides are available through `KESTRAL_DEV_FRONTEND_PORT`,
`KESTRAL_DEV_BACKEND_PORT`, `HOST_REMOTE_ORIGIN`, and `KESTRAL_DATA_DIR`.

Native and split development call the same host command functions and enforce
the same kernel action path. Their adapters differ: desktop uses Tauri IPC and
channels; split mode uses authenticated HTTP commands plus one credentialed
Server-Sent Events (SSE) stream over the same origin and tunnel. The stream
carries the bounded event replay feed; it does not open another port.
Command-list parity is enforced by a Rust test. Browser-host OAuth links open in
the browser, custom-surface progress is bridged by request ID, package paths and
File Broker paths refer to the Ubuntu host, and browser-local file dialogs are
intentionally not treated as host filesystem access.

For ChatGPT Codex sign-in from a browser client, **Device code login** is
preselected. Browser
login starts a loopback callback listener beside the provider worker on the
Ubuntu backend, so a callback to the client device's `localhost` cannot reach
it. Device-code login avoids that callback topology.

`npm run build` creates the static `host/build` directory for deployment.
For a site-specific build, set `VITE_HOST_API_URL` when running the build to
preconfigure the Host URL (for example,
`VITE_HOST_API_URL=https://api.kestral.example npm run build`). The released
browser-client ZIP is built without this override, so its default remains the
page origin. The setting supplies only a UI default, never an owner credential;
it does not configure the backend, allowed browser origin, or proxy.

Signing in to a tool server ends on `/api/mcp-oauth/callback` of the page origin.
If the page and the API have different origins, forward that path from the page
origin to the backend.

## Minimal Windows-to-Ubuntu release test

An SSH tunnel is the smallest safe test before configuring DNS and HTTPS. It
keeps both plain-HTTP listeners on Ubuntu loopback and carries their traffic
inside SSH. No `HOST_REMOTE_ALLOW_INSECURE_HTTP` exception is needed.

On Ubuntu, extract both release archives. Start the backend from the extracted
server directory:

```sh
export HOST_REMOTE_BIND="127.0.0.1:4310"
export HOST_REMOTE_ORIGIN="http://localhost:1420"
export HOST_RESOURCE_DIR="$PWD"
export KESTRAL_DATA_DIR="$HOME/.local/share/kestral-alpha-test"
./host-server
```

In a second Ubuntu shell, serve the extracted browser-client directory:

```sh
python3 -m http.server 1420 --bind 127.0.0.1 --directory /path/to/browser-client
```

In Windows PowerShell, keep this tunnel running and replace the SSH destination
with the same account and host used by the remote project:

```powershell
ssh.exe -N -L 1420:127.0.0.1:1420 -L 4310:127.0.0.1:4310 user@ubuntu-host
```

In another Ubuntu SSH shell with the same `KESTRAL_DATA_DIR`, run
`./host-server owner pair`. Open `http://localhost:1420` on Windows. The
pre-filled **Host URL** is `http://localhost:1420` (the static file server),
which cannot serve `/api/` requests. Change it to `http://localhost:4310`
(the forwarded backend port), then pair with that code. Use `localhost`
for both browser and Host URL; the configured browser origin must match exactly.
Loopback HTTP is accepted for local WebAuthn testing, but public deployments
require HTTPS.

The minimum acceptance result is:

1. The connection screen completes passkey pairing and the Kestral shell loads.
2. Apps, Settings, Artifacts, and System views load without remote transport errors.
3. **Sign out** revokes the server session and returns to the connection screen.

The connection screen leads with **Sign in with passkey**, or with pairing when
no passkey is registered yet. **Cancel** stops a sign-in or pairing at any step.
A pairing code is used up as soon as the backend accepts it, so a pairing that
is cancelled or fails after that needs a new code; the page says so. The page
warns at once when the backend accepts another address, and **Check connection**
names it; to make that possible `/api/auth/status` reports `HOST_REMOTE_ORIGIN`
without sign-in. **Sign out** asks first.

Starting another connection closes the previous event stream. A late response
from an earlier pairing, sign-in or sign-out attempt cannot change the active
connection in the client.
Signing out stops workspace polling and clears in-memory workspace data,
including unsent drafts. Signing back in loads the active profile again.
When a session ends on its own, for example because the backend restarted, the
sign-in page says so and unsent text stays in the tab until you sign in again
with the same passkey. Signing in with, or pairing, another passkey erases it.
While the backend does not answer, Kestral shows **Can't reach your Kestral
host** and keeps trying, also after a reload. A busy backend is retried silently:
it refuses a command before starting it, so nothing runs twice.
Chat selection and pending retry IDs are scoped to that host and profile.
4. Reconnecting and restarting `host-server` preserves the test profile.
5. Install a compatible test app package from its own checkout or release,
   approve its grants, and invoke one action from its custom surface. The final
   result and request-correlated progress must reach the browser.

From a source checkout, the compiled backend's authentication, exact-origin,
preflight, health, and command dispatch can also be checked without a browser:

```sh
cargo build -p host --release --bin host-server
node scripts/smoke-host-server.mjs target/release/host-server
```

## Environment

| Variable | Purpose |
|---|---|
| `HOST_REMOTE_BIND` | Backend bind address; defaults to `127.0.0.1:4310`. |
| `HOST_REMOTE_ORIGIN` | Required exact browser/WebAuthn origin. Public origins must use HTTPS; mismatches receive HTTP 403. |
| `HOST_REMOTE_RP_ID` | Optional WebAuthn relying-party ID. Defaults to the origin host and becomes immutable once a passkey is registered. |
| `HOST_REMOTE_ALLOW_INSECURE_HTTP` | Explicitly permits non-loopback plain HTTP. Do not use it for an Internet-facing deployment. |
| `KESTRAL_DATA_DIR` | Selects the backend's server-side Kestral data root. |
| `HOST_RESOURCE_DIR` | Packaged root containing `provider-worker/`; also seeds the shared worker resource root. |
| `KESTRAL_WORKER_RESOURCE_DIR` | Optional explicit resource root for the provider runtime and external agent workers. |
| `KESTRAL_PROVIDER_NODE` | Optional explicit Node executable for the bundled provider worker; must be set with `KESTRAL_PROVIDER_WORKER`. |
| `KESTRAL_PROVIDER_WORKER` | Optional explicit bundled provider worker script; must be set with `KESTRAL_PROVIDER_NODE`. |
| `KESTRAL_AGENT_NODE` | Optional explicit Node executable for external `agent-worker` packages. |
| `KESTRAL_DEV_FRONTEND_PORT` | Optional browser gateway and HMR port for `npm run dev:split`; defaults to `1420`. |
| `KESTRAL_DEV_BACKEND_PORT` | Optional host-local backend port for `npm run dev:split`; defaults to `4310`. |
| `KESTRAL_HOST_API_PROXY_TARGET` | Development-only Vite `/api` proxy target; defaults to `http://127.0.0.1:4310`. |
| `VITE_HOST_API_URL` | Optional browser-client build-time default Host URL; never contains an owner credential. |

## Network security

The backend refuses direct non-loopback plain HTTP unless
`HOST_REMOTE_ALLOW_INSECURE_HTTP=true`. Passkey authentication proves owner
identity but does not encrypt prompts, model traffic, or secret-entry requests.
For every non-loopback deployment, keep `host-server` on loopback and use an HTTPS reverse proxy, VPN,
encrypted tunnel, or equivalent secure transport. WebAuthn rejects public HTTP
origins even if the backend's unsafe HTTP bind exception is enabled. Do not add
a plain-HTTP exception merely to simplify deployment.

Passkey public credentials are stored atomically in
`remote-owner-auth-v1.json` under the selected profile. WebAuthn registration
and authentication challenges remain server-side and expire after five
minutes. The browser receives only public challenge options and its opaque
session cookie; provider credentials and Kestral secrets never cross this auth
boundary.

Remote events are a bounded feed. A client detects an evicted, selectively
dropped, or regressed sequence and refreshes authoritative state. Pending
approvals and missed events are recovered when SSE connects or reconnects.
Approval events retain only a wake-up ID in that replay feed; the browser fetches
full prompts from the authoritative current-pending endpoint, so resolved input
previews cannot be replayed as stale dialogs.
State-changing commands emit scoped refresh notifications even on failure,
because an operation can commit before its status refresh fails. A refresh
does not imply success. Clients retry kernel contention only for a structured
`kernel_busy` error with `retryable: true` returned before work begins. Plain
text from older hosts does not trigger a retry. Reading the identity list
does not trigger a workspace refresh. The browser rejects malformed event
and approval envelopes before delivery and retries snapshot recovery. This
requires no data migration.
A visible browser
also performs an infrequent authoritative reconciliation as a safety net. The
Ubuntu backend remains the durable authority even when the browser disconnects.

### Using a phone or tablet

Open the same trusted HTTPS address used for pairing. Where available, choose
**Add to Home Screen** or **Install app** in the browser menu. If the installed
window has its own cookie storage, sign in with your passkey again. While the
session is valid, a new tab or a relaunched app at the same address opens
without another sign-in.

Kestral needs a network connection. It marks API responses `no-store`, so the
browser keeps no copy of conversations, credentials or the session for offline
use. A service worker is installed only if you turn on
[notifications]({{ internal_link_prefix }}{% link permissions-and-files.md %}#notifications-from-routines)
in that browser. It shows them and stores nothing; signing out removes it.

#### When the phone locks or changes networks

The host finishes a message that it has accepted, even if the page is
suspended, closed or offline. Use **Cancel** to stop it; closing the page does
not. When the page returns, it asks the host about that message and shows one
of these outcomes:

- The reply is still being written. The page shows the text so far, adds to it
  about once a second, and **Cancel** works.
- The reply is finished and appears in the thread.
- The host never received the message. Its text returns to the composer with a
  notice. If the page itself was discarded, the text returns only when
  **Keep unsent text in this tab across reloads** was on.
- The host stopped before the reply finished. The message is marked as
  interrupted and is not repeated, because actions may already have happened.
  Check them, then choose **Send again** if you want a new reply.

Checking never sends a message again. Sending the same text yourself after a
failure reuses its request identity, so the host can recognize a message that
it already has.

By default, unsent text stays in memory. In browser Chat, **Keep unsent text
in this tab across reloads** saves current and future unsent text in the
tab's `sessionStorage` as plaintext. Only enable it on a trusted device.
Recovery requires the same passkey, host, profile and thread. It never sends recovered text
automatically. A submitted message is kept until its outcome is known, then
cleared; disabling the option or signing out clears this tab's saved drafts.
Browser tab duplication and session restoration can copy or retain storage.
Closing a tab or storage eviction can lose drafts.

#### What has been checked

Automated tests run the client in desktop Chromium with phone viewports from
320 to 412 CSS pixels wide, touch input, both color schemes, a reduced height
for the on-screen keyboard and cut connections.

A second test uses Chat in the browsers that ship with the phones' systems:
Safari on simulated iPhones (16e with iOS 26.2, 17e with iOS 26.5), and Chrome
124 and 133 on emulated Pixel 7 phones with Android 15 and 16. It goes through the systems'
own passkey dialogs, keyboards, lock screen and home screen. It checks:

- pairing, permission requests, new and existing chats, a long reply and
  **Cancel**;
- the message field and send button above the keyboard, upright and in
  landscape;
- a reply that continues while the phone is locked for a minute, and while the
  owner uses another app and the connection is lost;
- unsent text after a lost connection;
- adding Kestral to the home screen, signing in there, closing and opening it
  again, and signing out.

**These are simulated phones. No physical iPhone or Android phone has been
qualified yet**, and neither has a change from Wi-Fi to mobile data. An
installed iPhone app keeps its own login, so it asks you to sign in once more.
An installed Android app shares Chrome's login. While an Android phone is
offline, Chrome may open its own saved copy of the page, marked **Offline** in
the address bar. That copy does not update itself. Reload it once you are
connected.

To check a physical phone, use iOS Safari and Android Chrome over your HTTPS
address:

1. Pair or sign in with the phone's passkey.
2. Add Kestral to the home screen, open it from there and sign in if asked.
   Close it, open it again and confirm that you are still signed in.
3. Tap the message field. The field and the send button must stay above the
   keyboard, also with several lines of text and in landscape.
4. Send a message that takes a while, lock the phone for a minute and unlock
   it. The reply must continue or be complete, and the message must not be
   repeated.
5. Repeat step 4 while switching from Wi-Fi to mobile data, if the address is
   reachable from both.
6. Send a message in airplane mode, then reconnect. The text must return to the
   composer.
7. Open a permission request. Its heading, **Don't allow** and
   **Grant permission** must all be reachable.
8. Sign out and confirm that going back shows no conversation.

The SSE stream uses the same HttpOnly owner-session cookie as command requests.
The backend revalidates that session every 15 seconds and closes the stream when
the session is revoked or expires. Reverse proxies must pass `text/event-stream`
responses without buffering; Kestral also sends heartbeats and
`X-Accel-Buffering: no`.

Remote custom-surface actions return final results and request-correlated
transient progress. The replay feed is bounded: sustained pressure can evict
transient records, in which case the browser reports a sequence gap and
refreshes authoritative state. Transient progress itself cannot be reconstructed.
