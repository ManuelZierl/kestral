---
title: Contributing
layout: default
nav_order: 8
has_children: true
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Contributing
{: .no_toc }

1. TOC
{:toc}

## Prerequisites

- stable Rust toolchain;
- Node.js 22 and npm;
- platform dependencies required by Tauri 2;
- Node on `PATH` for MCP stdio conformance and packaged-app lifecycle tests.

Read [Architecture]({{ internal_link_prefix }}{% link architecture.md %}),
[Trust model]({{ internal_link_prefix }}{% link trust-model.md %}), and the repository `AGENTS.md` before
changing architecture. The five primitives are a closed set, MCP belongs in
the adapter/host boundary, and Chat, LLM Provider, and agent behavior remain
userland.

Product decisions follow the same priority order as the architecture: personal
workspace value first, an ecosystem-ready developer platform second, and
broader general-user access third. Before adding host behavior, establish why it
cannot remain app-owned, which recurring work it improves, and what resource,
interaction, compatibility, and support burden it adds. Tauri and a small kernel
do not by themselves prove that the complete product is lean.

## Run locally

```sh
cd host
npm install
npm run tauri dev
```

## Verification

The host crate bundles `THIRD-PARTY-NOTICES.txt` as a Tauri resource, so
generate it once (and after dependency changes) before building or testing the
host crate:

```sh
node scripts/generate-third-party-notices.mjs
```

```sh
cargo test -p app-host-kernel
cargo test -p mcp-adapter
cargo check -p host
cargo test -p host

cd host
npm run check
npm test
```

The browser tests drive the built client in Chromium against a real
`host-server` and a scripted local model, under the browser policy from
[Deployment modes]({{ internal_link_prefix }}{% link deployment-modes.md %}).
They cover phone viewports, keyboard use, lost connections, the instructions a
model receives, and installability:

```sh
cargo build -p host --release --bin host-server
cd host
npm run provider-worker:package
npm run build
npx playwright install chromium
npm run test:e2e
```

Set `KESTRAL_E2E_HOST_SERVER` to test another binary,
`KESTRAL_E2E_CHANNEL=chrome` to use an installed Chrome instead of a download,
and `KESTRAL_E2E_SCREENSHOTS` to an existing directory to keep a picture of
every view. The tool server sign-in test needs a credential store. On a Linux
computer without a desktop session, install `dbus` and `gnome-keyring` and run
`../scripts/with-keyring.sh npm run test:e2e`.

The **Qualify Chat on phone browsers** workflow repeats the main paths in
Safari on simulated iPhones and in Chrome on emulated Android phones, through
[Appium](https://appium.io). It runs when the browser client's shell, Chat or
sign-in changes, or when you start it by hand. The iPhones need macOS runners
and can wait for them. Each run keeps screenshots, logs and one evidence file
per phone. To add a check, edit `scripts/qualification/mobile/journey.mjs`.

### Change a host command or wire type

`host/src/lib/hostContract.ts` lists every host command, its arguments and
result, the views it refreshes, and every type that crosses to the frontend. It
is generated from the Rust source. After you change any of these in Rust, run:

```sh
cargo test -p host --lib write_typescript_contract -- --ignored
cd host && npm run check
```

The first command rewrites the file. The second one reports each place in the
frontend that no longer matches. CI fails if the file is out of date. If two
branches both changed it, keep either version and run the first command again.

The frontend decides on an error's `code`, not on its message. The host codes
are the variants of `CommandErrorCode` in `host/src-tauri/src/command_error.rs`.

Build the documentation locally from `docs/` with Ruby and Bundler:

```sh
cd docs
bundle install
bundle exec jekyll build --strict_front_matter
cd ..
node scripts/check-doc-links.mjs docs/_site /kestral
```

Without local Ruby, run the same build in a disposable container from the
repository root:

```powershell
docker run --rm -v "${PWD}/docs:/site" -w /site ruby:3.3 `
  sh -lc "bundle install && bundle exec jekyll build --strict_front_matter"
node scripts/check-doc-links.mjs docs/_site /kestral
```

`npm run qualify:provider` asks a real model everyday questions through the same
page: reasoning, a follow-up, German, a table, a file read through a tool, and
cancelling. It checks one fact in every answer and prints the times, so a new
provider or model can be compared before it is recommended. It is not part of CI:

```sh
KESTRAL_QUALIFY_URL=http://127.0.0.1:8080/v1 KESTRAL_QUALIFY_MODEL=MODEL npm run qualify:provider
```

`KESTRAL_QUALIFY_KIND` selects another provider kind and
`KESTRAL_QUALIFY_API_KEY` its key; the key needs a system credential store, and a
paid provider bills these questions. `KESTRAL_QUALIFY_DOCUMENTS` (a built
Documents package) and `KESTRAL_QUALIFY_FILES` (its fixtures) add questions about
attached documents. `-- longChat` compares what the model still knows of a long chat
without older messages, with a summary and with everything. The web research questions contact Wikipedia and arXiv; add
`-- qualify/provider.spec.ts` to run only the everyday questions.

The **Dictation qualification** workflow runs `scripts/qualify-dictation.mjs`
when dictation code changes. It drives Chat dictation in Chromium through
`host-server`, and in the packaged desktop app in WebView2 and WebKitGTK, with
synthetic microphones and a fake speech server, and on Linux decodes the received
clip with FFmpeg. `tauri.dictation-test.conf.json`
belongs to that test build only. A Linux AppImage needs
`--config src-tauri/tauri.appimage.conf.json` and `gstreamer1.0-plugins-bad` at
build time to include the plugins that microphone capture needs.

Before a release-bound change, also run workspace formatting, Clippy with
warnings denied, all features, frontend build, dependency audits, and the core
isolation gate used by `.github/workflows/ci.yml`.

### Apps in this repository

Each folder in `apps/` is a complete app with its own `package.json`, license,
README, dependencies, tests, and version. Check one or all of them the way CI
does:

```sh
node scripts/check-app.mjs chat-export   # one app
node scripts/check-app.mjs               # every app
node scripts/check-app-isolation.mjs     # Kestral must not depend on an app
```

`check-app.mjs` copies the app out of the repository, installs its own
dependencies, runs its audit, `check`, `test`, `test:package-schema`, and
`test:reproducible` scripts where it has them, and requires the build to
reproduce the committed `dist/`. When a package changes, raise the version in
`package.json` and commit the new `dist/`: Kestral refuses two different packages
with the same version. Never change an app ID, because installed apps and their
data are bound to it.

`examples/action-script` is an experiment that you can install. Its engine tests
use the kernel crate, so it is not one of the independent apps in `apps/`. The
template in `packages/create-kestral-app` is tested on its own.

Architecture-boundary changes must preserve focused evidence for these failure
and recovery cases:

| Contract | Required evidence |
|---|---|
| Package inspection and lifecycle | Inspection executes no package code; checksums/signatures and manifest consistency fail closed; permission prompts occur; update, revert, disable, and uninstall drive normal kernel install/teardown paths. |
| Durable kernel transaction | Injected failure before commit leaves memory unchanged; durable-write-before-memory-swap recovers the candidate; grants, revocations, ledger, and artifacts survive restart. |
| Crash recovery | An active Run becomes `interrupted` exactly once; corrupt state aborts startup; a second host cannot acquire the state lock. |
| Multi-file workspace transaction | Prepared work is discarded, committed work completes idempotently, and rename/delete batches recover together. |
| Provider worker | Strict protocol, conversion, OAuth, credential rotation, cancellation, fake-provider behavior, packaged runtime version, and no ambient authentication. |
| Agent worker | Strict protocol and bounds, mediated child model/tool Runs, recursion exclusion, cancellation, transcript provenance, Chat fallback, and real package startup. |
| Trust presentation | Trusted-chrome approval/OAuth tests and custom-surface progress/cancellation tests preserve the UI boundary. |

## Branch and release model

`main` is the release branch. Feature and fix pull requests target `develop`,
the staging branch that is promoted to `main` when it is ready for release. The
combined `v-main` candidate uses the same CI matrix. Pull requests to any of
these branches and pushes to them run Linux and Windows tests, app and app-creator checks, native Windows
credential integration, and package builds with artifact-size budgets.
A `v*` tag contained in `main` runs the release workflow,
verifies the tag against every product version, reruns the release gates on
Linux and Windows, builds both platform artifact sets, requires the complete
matrix, writes and verifies checksums, and marks versions with `-alpha.N` or
`-beta.N` as GitHub prereleases.

A release needs measurements of its own files, so it starts with a candidate.
Run the **Release** workflow manually on `develop` or `main` with **candidate**
checked: it builds and checks everything, but accepts evidence that still says
`PENDING`. Pass the number of that run as `run_id` to the qualification
workflows below, then complete the evidence.

Before creating a tag, run the **Release** workflow again from the intended
`main` commit, without **candidate**, and enter the manifest version without a
`v` prefix. This
`workflow_dispatch` path executes validation, both platform builds, artifact
download, matrix checks, provenance, and checksums, then retains the assembled
release as a workflow artifact without creating a GitHub Release. Only a `v*`
tag push enables the publish job and its repository write permission. The tag
workflow rebuilds and retests the tagged commit; it publishes the assembled
artifact downloaded within that same run, not the earlier manual-run bytes.

### Promoted app gate

`release/promoted-apps.json` is the release roster for app compatibility
claims. Each entry names an HTTPS repository, full source commit, package
version, host-canonical package SHA-256, the oldest host version the package
accepts, the exact host version it was tested with, extension
contributions, and a SHA-256-pinned external evidence URL. The release workflow
verifies that each source commit exists in its declared GitHub repository,
downloads only the evidence document, and checks it against
`schemas/external-app-release-evidence.schema.json`. The roster of
`v0.1.0-alpha.1` names the separate repositories in which these apps lived at the
time, so those repositories and their releases must stay online. For later
releases, apps from `apps/` name the Kestral repository.

Run the local contract tests with:

```sh
node --test scripts/check-alpha-release-evidence.test.mjs
node scripts/check-alpha-release-evidence.mjs
node --test scripts/check-promoted-app-contracts.test.mjs
node scripts/check-promoted-app-contracts.mjs
```

The release-only form also requires a complete report, immutable evidence, and
remote commits:

```sh
node scripts/check-alpha-release-evidence.mjs \
  --require-complete \
  --release-commit <full-release-commit>
node scripts/check-promoted-app-contracts.mjs \
  --require-evidence \
  --verify-remotes \
  --release-commit <full-release-commit>
```

Evidence cannot name the same commit that first records its own hash. Use one
clean tested core commit for the candidate binaries and lifecycle runs, then one
metadata-only commit that fills `tested_core_commit`, `evidence_url`, and
`evidence_sha256` in `release/promoted-apps.json` and completes
`release/v<version>-evidence.md`. Release validation requires the tested
commit to be an ancestor and refuses any intervening change outside those two
release metadata files. The tested core commit is an executable/build source
freeze; changing any source or build input requires a new candidate.

### Desktop performance qualification

After `0.1.0-alpha.1`, complete release validation also requires one fenced
block tagged `desktop-performance-v1` in **Performance Baseline And Ceilings**
of the release evidence Markdown. Its contents are a JSON object with
`windows` and `linux` records. Each record requires:

- `machine`, `os`, `artifact` and `method` strings describing CPU, RAM,
  OS build, exact desktop artifact filename, sampling tools, process-tree
  accounting and readiness detection. Set `sha256` to the artifact's 64
  lowercase hexadecimal digest. Record hashes from the actual tested files.
- `endpoint` set to `chat-input-ready`. Time from launch until the Chat
  composer accepts input, not until a window appears or an API responds.
  Record at least ten launches each with a fresh profile (`freshMs`) and
  with a previously opened profile (`retainedMs`), as numeric arrays in
  milliseconds. Record OS cache conditions separately in `method`.
- `firstLaunchMs`: the single first launch after installation on a machine
  that never ran Kestral, timed the same way. One launch cannot be a
  percentile, so it stays out of `freshMs` and has its own ceiling.
- `settleSeconds` of at least 30 after readiness with no active work. Then
  sample the full desktop process tree once per second for at least ten
  seconds, preferably over several of Kestral's 30-second refresh cycles.
  Record numeric arrays `idleCpuPercent` (100 is one logical core) and
  `idleRssMiB` (summed resident memory or Windows working sets).

The complete checker prints nearest-rank p50 and p95 and refuses a release
above these ceilings. The observed ranges cover the four published
`v0.1.0-alpha.1` desktop artifacts in one workflow run:

| Value | Ceiling | Windows | Linux |
|---|---|---|---|
| First launch | 20,000 ms | 8,253–11,874 ms | 2,418–3,297 ms |
| Fresh profile, p95 | 10,000 ms | 4,212–7,132 ms | 1,861–2,642 ms |
| Retained profile, p95 | 5,000 ms | 1,012–1,045 ms | 1,108–1,434 ms |
| Idle CPU, p95 | 10% of one core | 4.5–7.5% | 1.0–2.0% |
| Idle resident memory, p95 | 768 MiB | 512–523 MiB | 739–746 MiB |

Hosted virtual machines without a GPU produced these numbers, so they detect
regressions but do not describe a representative desktop. The samples are in
`release/qualification/v0.1.0-alpha.1/`. Two ceilings follow from measuring:

- The first launch on Windows took between 7.8 and 14.8 seconds in the runs made
  while choosing these limits, against 4 to 7 seconds for later launches with a
  new profile. Its separate ceiling lets the fresh-profile ceiling stay at
  10,000 ms.
- Idle CPU was provisionally limited to 5%. The process tree is idle in most
  samples, with short bursts about every 30 seconds, which matches the interval
  at which Kestral refreshes its views. The cause was not profiled. On Windows
  the p95 of the same build moved between 3.0% and 7.5% from run to run while
  the average stayed below 1.3%, so a 5% limit passed or failed by chance.

The memory ceiling is unchanged and leaves little headroom on Linux.

The **Qualify desktop performance** workflow measures the NSIS installer,
portable archive, `.deb` and AppImage with this method, applies the ceilings and
prints the finished block. Start it with `tag` for a published release, or with
`run_id` for the assembled candidate of a manual **Release** run, and copy the
block into the release evidence. Review the sample provenance and hashes
manually: the checker validates the supplied records and limits but cannot
attest how a desktop was measured.

### Cross-machine qualification

`qualify-cross-machine.yml` qualifies the split deployment on demand and for
pull requests that change it. It starts two KVM virtual machines on a private
network, configures the first from
[Secure LAN access]({{ internal_link_prefix }}{% link lan-access.md %}) and
drives the browser client in Chromium on the second. It runs once with the
published release archives and once with archives built from the change.
`split-deployment.mjs` covers the deployment itself, `lan-access.mjs` everyday
use of the LAN setup, including firewall, restarts and recovery.

The scripts are in `scripts/qualification/cross-machine/`. They read the
Caddyfile and the service unit out of the guide, so changing either changes
what is tested. Each run uploads JSON records with the archive hashes and every
observation. Commit a record under `release/qualification/<version>/` only
unchanged from the run it names.

### Promoted app lifecycle evidence

Create one evidence document per promoted app from the exact clean source
commit and package digest. For an app in `apps/`, print the digest with
`node scripts/app-release-evidence.mjs <app>` and run the **App release evidence**
workflow with the recorded observations; it publishes the document. Retain the workflow log and record a concrete
observation for every required result:

1. Inspect the real package and confirm no package code executes during review.
2. Deny an applicable permission or cancel permission issuance and confirm no
   denied grant appears. For an app requesting no grants, cancel installation at
   the host confirmation boundary and confirm no app state is created.
3. Activate the package and confirm its expected surfaces or headless provider.
4. Complete one representative user action through Kestral's normal action path.
5. Restart the host and verify activation plus retained state.
6. Update from the preceding published package and verify app-owned and
   host-owned state is preserved or explicitly migrated.
7. Disable and re-enable the app, confirming authority is absent while disabled
   and restored only through normal activation.
8. Uninstall once with data retained, reinstall, and confirm the retained data.
9. Uninstall a separate test installation with data purged and confirm package,
   app data, app config, and app secrets are absent while Runs and artifacts
   retain their normal provenance.

The first alpha evidence pass used these predecessor packages for the update
step. They come from the separate repositories of that time.

| App | Predecessor tag | Source commit | Package digest |
|---|---|---|---|
| Chat Export | `v0.1.2` | `eefa30453d49b56854721b6f9862a1237f28ede7` | `sha256-f3db008300e50ff0f13c3c52422da64db6e8c1812d25d181896d6b887674d31d` |
| Kestral Pi | `v0.1.2` | `5de81454cfdc678c47abc1287214e8bf6428b197` | `sha256-dc6ff954ce2d916d90ea58e63ea07647420de1d1252904b806e345f085d60c67` |
| Excalidraw | `v0.1.3` | `22a2257dcd83a477c8bfaf2c99f07c6c33fe1aec` | `sha256-063c66203da45230c69a30435616e0b391a894eaede6e2fa37f4d44e864a1b0b` |
| Model Profiles | `v0.1.1` | `ea1f3e98c1d9507d365eb9efe362f384cf613e16` | `sha256-a97fc2c1a8215c0f7ba5baa35bcdf39097b254a507f9b37c10e2010a8e6caf5a` |
| Goal Chat | `v0.1.0` | `eac8bec91cb45bf3a6277d33dfd2e76aac8ac571` | `sha256-5bf5933dbda341aeef3942f4104a5d9789c6a697144e26749b78926231f3dff2` |

The evidence document must identify the exact host commit, workflow URL,
timestamp, and tested platforms. `source.clean` must be `true`; every lifecycle
status must be `passed`; and every observation must identify what the retained
run actually proved. A dirty core checkout, dirty app checkout, missing evidence,
unreachable source commit, changed evidence bytes, host mismatch, or extension
contract mismatch blocks release publication.

### Linux package qualification

The **Qualify Linux deb** workflow installs one exact `.deb` on clean Ubuntu
containers. An ordinary user then launches Kestral, configures a loopback
provider with a disposable credential, chats, restarts, removes the package,
reinstalls it and purges it. The workflow fails if the package carries
maintainer scripts, services, setuid files or paths outside `/usr`, if a
packaged file stays behind, or if removal changes the profile. Other traces,
such as package-manager logs, are recorded.

Start it with `tag` to test a published release, or with `run_id` to test the
assembled candidate of a manual **Release** run before tagging. Pull requests
that change the harness test the workflow's default tag. Every run uploads one
JSON record per Ubuntu version.

Cite the workflow run, artifact hash and result in the release evidence before
tagging. After the tested core commit only the two release metadata files may
change, so commit the JSON records to `release/qualification/v<version>/` once
the release is published. The evidence report attached to a published release is
never rewritten; later results for the same bytes only add records there.

## Non-administrator release verification

The supported installer must work from a standard Windows account. Do not run
this acceptance pass from an elevated terminal.

The **Qualify Windows standard account** workflow automates most of this pass.
It creates a non-administrator local account on a new hosted machine and, as
that account, installs, uses, restarts and uninstalls the exact NSIS installer,
then repeats the use with the exact portable archive. It fails if a step needs
elevation, if a Kestral service, program directory or installed-program entry
appears machine-wide, or if removal alters the profile. Start it with `tag` for a published release, or with `run_id` for the
assembled candidate of a manual **Release** run. Cite the workflow run, artifact
hashes and result in the release evidence before tagging. After the tested core
commit only the two release metadata files may change, so commit the JSON
records to `release/qualification/v<version>/` once the release is published.
The evidence report attached to a published release is never rewritten.

The workflow installs silently and records SmartScreen and policy settings, not
prompts. Do the following by hand for what it cannot see: the browser download
with its SmartScreen warning, the installer pages, and a consumer edition.

1. Build the exact Windows installer with
   `cd host && npm run tauri build -- --bundles nsis`. MSI is not declared for
   the alpha because Tauri/WiX rejects its SemVer prerelease identifier.
2. Use a clean Windows VM snapshot or a separate standard local user with no
   prior Kestral profile. Ensure `node` is absent from `PATH` if possible.
3. Start `kestral-0.1.0-alpha.2-windows-x86_64-nsis.exe` normally. A UAC credential or consent
   prompt is a release failure. Confirm the destination is under the user's
   local application data, not `Program Files`.
4. Launch Kestral from the Start menu. Confirm Chat, LLM Provider, and File
   Broker appear; navigate through Apps, Artifacts, Settings, and System; close
   and reopen the app; and confirm startup remains clean.
5. Add and remove a disposable provider credential and confirm Windows
   Credential Manager is used without elevation. Do not use a real production
   credential for release QA.
6. If testing the Kestral Pi app, use the
   documented user-level unsafe-backend opt-in, send one agent message, then
   remove the app and clear the opt-in.
7. Uninstall Kestral from the current user's Installed apps page. Uninstallation
   must not request elevation. Confirm the application files are removed; keep
   or delete the profile intentionally according to the test case.

Record the Windows version, account type, installer SHA-256, install path,
whether UAC appeared, first-launch result, restart result, credential result,
and uninstall result in the release notes or release checklist. Code signing
changes SmartScreen reputation but does not change this per-user privilege
model.

## Release signing

For Windows and Linux, the signing identity is the `ManuelZierl/kestral`
GitHub Actions workflow `.github/workflows/release.yml` at the exact `v*`
tag. Repository maintainers control the workflow, tags and release access.
The signing job uses GitHub OIDC (`https://token.actions.githubusercontent.com`)
to obtain a short-lived Sigstore certificate for an ephemeral key. No maintainer
stores a reusable signing key. Public attestations are transparency logged.
Protect workflow changes and tag creation as signing authority.

Only tag pushes sign. The release commit must belong to `main`. After assembly,
the signing job creates one detached SLSA provenance bundle covering the NSIS
installer, portable ZIP, extracted Kestral executables, AppImage, deb, server
archive, browser client, metadata and checksum list. The publication job
checks the downloaded hashes and verifies each subject against that bundle,
workflow, tag, commit and GitHub-hosted runner policy before uploading.
`RELEASE.sigstore.json` is the signature itself, outside `SHA256SUMS.txt`.
Manual builds remain unsigned and unpublished.

See [independent verification]({{ internal_link_prefix }}{% link getting-started.md %}#verify-the-release-signature).
These signatures authenticate release bytes; they do not establish Windows
publisher reputation or configure Linux package-manager trust.

## Alpha testing checklist

Reports should identify the exact artifact, version, commit when source-built,
and SHA-256. Exercise the applicable cases rather than only confirming that a
window opened:

- Windows version and edition, and whether the device is managed or unmanaged;
- NSIS or portable ZIP, whether elevation was requested, and the exact
  SmartScreen or corporate-policy message;
- clean-machine startup and installed WebView2 availability;
- Ubuntu or other Linux distribution and desktop environment;
- AppImage executable-bit/startup behavior and `.deb` install/remove behavior;
- startup time and idle memory after initial bootstrap;
- provider configuration with disposable credentials and secrets removed from
  reports;
- Chat without Kestral Pi, then optional Kestral Pi installation and one agent
  interaction;
- profile, Chat, app, and artifact persistence after restart;
- package inspection, installation, one representative action, restart, update,
  disable/enable, keep-data removal, and purge-data removal for Chat Export,
  Kestral Pi, Excalidraw, Model Profiles, and Goal Chat;
- permission prompts, denials, revocations, and resulting capability behavior;
- Ubuntu backend/static browser-client connection, exact origin, HTTPS or
  encrypted tunnel, disconnect/session clearing, server-side file access, and
  one successful action from an independently built test app's custom surface;
- forced process termination, restart, interrupted Run recovery, and visible
  corrupt-state failure where safely testable;
- Windows uninstall without elevation, Linux package removal, and retained or
  purged data according to the selected test case.

Use the repository's **Alpha bug report** issue template. Include exact steps,
expected and actual behavior, relevant logs or screenshots with tokens and
secrets removed, and whether the problem reproduces after restart.

Rust unit tests live in child modules (`src/foo/tests.rs`), not inline test
blocks in production files. Integration tests live under each crate's `tests/`
directory. Frontend unit tests use Vitest and jsdom; browser tests live in
`host/e2e/` and use Playwright.
