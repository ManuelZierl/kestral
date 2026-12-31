# Hindsight Memory

A Kestral authoring example for durable, provider-independent memory backed by
a self-hosted [Hindsight](https://github.com/hindsightai/hindsight) server.
Core CI qualifies this in-tree example, but Kestral never bundles or installs
it at startup. User documentation, deployment, supported export formats, and
limitations are on the docs page `docs/hindsight-memory.md` (**Extending
Kestral → Hindsight Memory example**).

## What it proves

- An `mcp-stdio` backend with a versioned app-data file and a migration command.
  The backend contract (`src/backend/tools.mjs`) is the single source for both
  the advertised MCP tools and the manifest's capabilities.
- Opt-in external processing: nothing but health and version checks reach the
  server until the owner states where Hindsight processes data and confirms.
  Consent names one exact address; redirects are refused.
- Import adapters for ChatGPT, Claude, and Gemini exports, plus plain-text
  memories and instructions (`src/backend/adapters.mjs`). The dashboard inlines
  the same source at build time, so preview and backend validation agree.
  Malformed records are reported without losing valid ones.
- Idempotent, resumable imports with deterministic Hindsight document and
  operation IDs and a source ledger with provenance.
- Namespaces mapped to separate Hindsight banks, each bound to Chat or one
  named identity. The `memory.recall`, `memory.query`, `memory.summarize`, `memory.put`, and
  `memory.delete` tools implement Kestral's scoped memory contract
  (`x-kestral-memory-v1`), so every call needs an exact
  `memory-ns:<namespace>` grant, and the backend also checks the namespace's
  principal against the host-bound caller. The live conversation reaches them
  through `x-kestral-host-input`, so its off switch applies.
- An optional server API key declared as a connector secret. Kestral delivers it
  with each call; the backend keeps it out of its state and errors and sends it
  only to the confirmed address.
- Opt-in recall before Chat answers through `memory.recall`, which Chat calls with
  the message just sent. Chat shows the memories used, or why there were none.
- A Chat `thread-principal-actions` contribution for opt-in automatic capture. Each conversation uses only its own principal's namespaces, with a
  per-conversation off switch. Host-managed config holds the switches.
  The strip saves a fingerprint of the completed messages, so a remount does not
  store them again.
- Inspect, correct, forget, reindex, retention, and namespace deletion, each
  with a truthful capability effect and grant condition.

## Build and test

From this directory, with Node.js 22 or newer and no dependencies:

```bash
npm run build
npm test
```

`npm run build` reads only `src/` and writes `dist/` with deterministic asset
digests. The tests:

- rebuild in a temporary directory and compare the result with the tracked
  package;
- run the import adapters against synthetic exports in `test/fixtures/`;
- drive the real backend against an in-process fake Hindsight API
  (`test/fake-hindsight.mjs`), covering consent, cross-provider recall with
  provenance, idempotent reimport, namespace principals and scoped calls,
  artifact put and delete, correction and deletion, exclusion, outage and resume, retention, and state
  recovery;
- exercise the MCP stdio server and the migration command as child processes;
  and
- execute the packaged surface scripts with a small DOM and host fake.

The fake is a contract double for the endpoints the app uses. It is not a
substitute for testing against a real Hindsight server; `docs/honest-gaps.md`
records what has been checked against one. The host test suite
also inspects `dist/` with Kestral's authoritative package validator
(`host/src-tauri/tests/hindsight_memory_package.rs`) and installs it into a
kernel to prove that the kernel and host binding deny cross-identity recall
(`hindsight_memory_denies_cross_identity_recall` in
`host/src-tauri/tests/packaged_app_lifecycle.rs`).

## Install

Install the `dist/` directory through **Apps → Install an app**. Release builds
of Kestral additionally require the unsafe-native-backend opt-in, because the
Node.js backend is not OS-sandboxed.
