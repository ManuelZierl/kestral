---
title: Alpha limitations
layout: default
parent: Operations
nav_order: 3
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Alpha limitations

The following limits are part of the `0.1.0-alpha.2` testing boundary, not
hidden fallback behavior.

## Platform and distribution

- Windows and Linux packages are built by CI, but the alpha has limited
  clean-machine and distribution coverage. macOS artifacts are not produced.
  The Windows artifacts are qualified as a standard account on hosted virtual
  machines only. The interactive installer pages, the SmartScreen prompt, a
  machine without a WebView2 runtime, consumer editions and managed devices are
  not covered.
- Downloads carry detached signatures only, and `v0.1.0-alpha.1` has none.
  Windows SmartScreen can show **Unknown publisher**, and managed application-control policy can block the
  installer, portable executable, application, or uninstaller completely.
  Signing trust and administrator rights are separate; the current-user NSIS
  and portable ZIP are not intended to require elevation.
- Linux AppImage and server archives normally run without root; `.deb`
  installation normally requires root or `sudo`. Managed Linux policy and
  package-source warnings can still apply. The `.deb` is qualified on clean
  Ubuntu 22.04, 24.04 and 26.04 containers with a virtual display, not on other
  distributions or on a physical desktop.
- No MSI is published for the alpha because the current Tauri/WiX bundler
  rejects a non-numeric SemVer prerelease identifier.
- The frontend dependency audit can still report moderate advisories in
  development tooling, including Vitest's mocker and the MCP SDK's Hono
  dependency. High-severity npm audit findings remain a release failure.
- App packages install from directories, public HTTPS Git repositories, or one
  folder of such a repository. In a folder address the branch or tag name cannot
  contain a slash.
  `.ahpkg` archive ingestion and private Git authentication are not supported.
- External source-built apps can require their own runtimes; normal product
  startup does not.
- The base installer bundles the provider worker, its pinned provider SDK graph,
  and a Node runtime. Apps are built and tested on their own and are not
  part of the installer. CI now enforces release-artifact size ceilings for the Linux
  AppImage, Debian package, backend archive, browser client, Windows portable
  archive, and NSIS installer. Complete release validation after
  `0.1.0-alpha.1` also enforces p95 ceilings for fresh and retained desktop
  startup to Chat input and for settled idle CPU and memory on Windows and
  Linux. The published baselines for `0.1.0-alpha.1` come from hosted virtual
  machines without a GPU, not from representative desktops. Per-worker
  resources, app startup, and time to first useful result still lack published
  baselines and regression ceilings. "Lean" is therefore partly release-gated,
  not yet a complete runtime performance contract.

## Isolation and app runtime

- Grants, Runs, and provenance cover actions mediated by Kestral. They do not
  observe or constrain direct actions by an unsandboxed native process.
- OS isolation covers backends that declare `sandboxed`, including agent
  workers, their migrations, and configured stdio servers using the default
  connection, on Linux x86-64 and ARM64, Windows, and macOS. It is proven by
  automated adversarial tests on GitHub-hosted runners, not on a range of real
  desktops. Kestral itself has no supported macOS release.
- The sandbox sets no resource quotas. On Windows it does not separate the
  clipboard and other shared state of the desktop session, or cover files that
  are already open to all app packages. On macOS it depends on `sandbox-exec`,
  which Apple has deprecated, and a hostile process can outlive the host while
  staying confined.
- In the Windows sandbox, a Node.js backend can start child processes only with
  inherited `stdio`. A piped call hangs, and the `NUL` device is unavailable.
- Existing packages keep the mode they declare. The packages under
  `apps/` and `examples/` still declare `unsandboxed`, except Documents on Windows and macOS.
- Configured stdio servers with relative script/asset paths require an explicit
  owner choice to run without isolation.
- Google AI Pro and Ultra subscriptions cannot be used directly. Google allows
  that only for listed apps, and Kestral is not one. The Antigravity app
  uses the official CLI instead and has not been tested with a live Google
  account. Its approval of native actions depends on the CLI honoring a
  workspace hook; Kestral stops a task that skips it, but only after that action
  ran. Model, billing source and quota are the CLI's own report. Kestral cannot
  tell whether a Workspace or Google Cloud sign-in is billed per use.
- Release builds require a user-level opt-in before any unsandboxed native app
  can activate. The opt-in is host-wide rather than scoped to one package.
- Custom app UI is sandboxed in an opaque-origin iframe, but OS-level per-frame
  process isolation is not guaranteed.
- As a conservative alpha guard, every sandboxed custom surface own-provider
  `read-only`/`local-write` invoke requires a host-owned physical confirmation
  before the frame may forward the request. This intentionally applies even
  when the current standing grant is `silent` or `notify`: using a frontend
  grant snapshot to decide whether confirmation is needed creates a race if
  authority changes before kernel preparation. The frame cannot synthesize the
  host confirmation. This is a frontend guard, not a single-use attestation
  consumed by the kernel. Capability effects remain provider-declared, so the
  guard does not independently prove that the declared effect matches the
  app's implementation. A `requires-approval` grant always prompts separately
  through trusted chrome, so these requests can require two confirmations.
- App backends have no general crash-loop or automatic restart policy. The Apps
  screen exposes failed startup state and a manual retry that tears down the
  failed lifecycle and reactivates the same inspected revision through the
  ordinary enable path.
- The file broker resolves a requested path, proves the result is inside the
  granted resource root, and then re-opens it by path. The opened handle is
  checked to be the same file the containment check saw, but a directory
  component replaced between resolution and open can still be followed
  consistently by both steps. Closing that window needs component-wise
  `openat`/`O_NOFOLLOW` resolution. Treat a brokered directory as trusted if
  another local process can modify its directory entries concurrently.
- Packaged MCP backends do not yet initiate child Runs, consume minimized
  events, or propose multiple typed artifacts through the child protocol.
- A packaged stdio backend holds its own secrets in ordinary process memory
  while it serves a call. The host redacts only verbatim copies, of at least
  four characters, from results and errors. It does not recognize encoded,
  split or shortened copies, or an earlier value that a backend kept after the
  owner changed or cleared it. Text a backend writes to its error stream or
  data directory is not checked. Packaged HTTP
  backends cannot receive secrets at all.
- The Web Search app's Brave Search service has been checked against
  Brave's live endpoint only with an invalid key. Its result handling follows
  Brave's documentation and has not been qualified with a paid key. Brave's
  standard terms do not allow storing results, while Kestral keeps every
  search result as an artifact.
- Web Search cannot sign in, run JavaScript, read scanned PDFs or reach hosts
  that have only an IPv6 address, and it does not check robots.txt or the terms of
  a site. It chooses passages by words, so a page that answers in other words can
  lose its best passage. In a small check with Wikipedia and one arXiv paper, the
  text given to the model held all 18 expected facts of 12 questions at the
  default budget, and 15 at 6,000 characters. Dates come from the page itself and
  are often missing.
- The same 2B model used **Web research** unreliably in the real Chat page. Of
  four tries to summarize a PDF address, two sent the address, one left it out and
  one answered from memory without a tool. It read a 16,000-character result too
  slowly on four CPU cores to answer within the 120-second limit. Only small
  local models were tried.
- One **Web research** approval covers pages that are chosen only afterwards, from
  the results of the approved searches. Those sites learn the address of the host.
- Local-only content can reach a search service through model-written query
  text. The cloud attachment egress check covers artifact resources, not the
  text a model writes into a capability input with data scope `none`, so a
  query or address given to Web Search's `web.search` or `web.research` can carry
  anything the model saw. Only the per-use `requires-approval` review of each call
  protects it.
- The Hindsight Memory app (`apps/hindsight-memory`) binds each
  namespace to Chat or one named identity, and its memory tools require an
  exact `memory-ns:<namespace>` grant held by that principal. Its dashboard
  tools, such as `search` and `apply_retention`, are not namespace-scoped: a
  holder granted one can use it on every namespace. Its automatic
  capture and recall run under the app's own all-conversation Chat grants. The
  app, not a grant, limits each conversation to namespaces of its own principal,
  which Chat states through `thread-principal-actions`. Copies of identity
  conversations that version 0.2.0 stored in Chat's memory stay until the owner
  forgets them. The app reports a source as stored when Hindsight accepts it and
  does not see a later extraction failure. Automatic recall applies to the
  next Chat turn. Scheduled retention needs an owner-created routine and runs
  only while Kestral runs. Its backend has been run against a real
  Hindsight 1.3.3 server with API-key authentication and a small local model,
  with synthetic exports only: import, recall, identity isolation and forgetting
  worked, while `memory.summarize` exceeded the app's two-minute limit on that
  slow machine. It has not been qualified with real provider exports.

## Document retrieval

These limits apply to the optional Documents app (`apps/documents`).

- On Linux the Python library server is an unsandboxed native backend and only
  its parser is confined, in a Bubblewrap namespace of its own. On Windows and
  macOS both run in Kestral's backend sandbox, so a parser taken over by a
  hostile document could also read or change that library's index, though not
  other files or the network. macOS does not enforce a memory limit: the parser
  checks its own use twenty times a second and stops above 768 MiB, which a
  taken-over parser could disable.
- Library files are limited to the configured budget and an 8 MiB ceiling,
  files attached to a message to 32 MB. A registered
  file needs two separate answers, one for reading it from the File Broker and
  one for sending it to the Documents backend; a file chosen on the device needs
  only the latter. In browser-host mode that file is on the browser's machine.
- Preview and indexing ask only in the custom-surface guard above, which the
  kernel does not consume. Set them to per-use approval in **Settings →
  Permissions** to add the kernel's own question.
- Large File Broker reads recognize a changed file by its identity, size and
  timestamps; ranged reads also refuse a file modified within the last two seconds. A program
  that rewrites a file and restores all of these can go unnoticed. On Windows a
  ranged read refuses a file that another program holds open for writing.
- Whether a model reads images comes from the bundled model catalog or, for
  Ollama, from the server. Other servers do not say, so Chat can only report the
  provider's refusal. Image input through the desktop webviews and phone cameras
  has not been checked on physical devices.
- Retrieval compares words. Search by meaning needs an embedding server on the
  same computer and works only for attached documents on Linux. Text recognition
  covers printed text in the bundled languages. There is no visual reasoning.
  In measurements on a 474-page German and a 2,067-page English PDF made from
  public question sets, the right page was among the selected passages for 97 %
  and 98 % of the questions; real scans, tables and layouts were not measured.
  Documents reports image
  regions on PDF text pages, OCR-only pages and images, embedded DOCX images
  and objects, and XLSX charts or drawings as unread regions in previews and
  search results. Vector drawings and PDF table layout are not detected, and
  Chat's **Document excerpts** panel does not display those regions.
- The packaged MCP backend cannot stream progress to the surface, so
  Documents shows only which step is running. A parser that has started
  cannot be cancelled; it finishes within its limits and its result is not
  indexed.
- If the document app is removed, its text goes with it. Chat keeps the file but
  does not hand it over again; attach it again. If that app is not running when a chat is deleted, Chat cannot
  have the text deleted; it stays in the app's own list.
- Library search does not yet use the app settings that Kestral sends with each
  call. The excerpt-count budget therefore takes effect after the next indexing.
- Attached documents were tried in the real Chat page with one 2B model on four
  CPU cores, once per question: a scan, a Word table, a spreadsheet and a German
  question were answered correctly with the right file, a value from a PDF table
  came from the wrong column. In another run the same model called unrelated
  tools until Chat's step limit instead of answering; Chat now tells the model
  that no tool is needed.
- Grounded Chat answers were qualified only with small local text models, nine
  questions and five short synthetic documents. The facts they gave were right,
  but they left the source out of some answers and one model never finished the
  question about an unread picture; the
  [recorded results](https://github.com/ManuelZierl/kestral/tree/main/apps/documents#answers-from-a-real-model)
  list them. Larger libraries, real documents and other models are untested.
  Kestral does not verify that a model quotes or attributes an excerpt
  correctly.

## Created files

These limits apply to the optional Analysis app (`apps/analysis`).

- Programs are JavaScript. There is no Python and no library beyond charts, tables
  and PDF. Whether a program answers the question depends on the model, and no
  comparison of models was made.
- Charts are SVG. There is no PNG, DOCX or PPTX output and no chart that a
  spreadsheet program can edit. PDF fonts cover Latin, Greek and Cyrillic.
- A program reads files attached to the current chat, not files from the File
  Broker, attached images' text, or files that an earlier run created. Download
  and attach those.
- All files of one run travel through one message of the backend, so they are
  limited to 5 MiB, and Kestral does not accept more than 6 MiB from any app.
- Created files leave the workspace only through **Download**; there is no way to
  write them to a folder on the host.

## Images

These limits apply to the optional Images app (`apps/images`).

- Creating and changing a picture was tested with a local stable-diffusion.cpp
  server and a small model. No provider was tested, neither its answers nor what
  it charges.
- The app knows no prices. The cost is the owner's own entry, and the monthly
  limit counts requests, not money.
- Only servers with the OpenAI-compatible image API work. The interfaces of
  ComfyUI and Stable Diffusion WebUI do not.
- There are no masks: a change always applies to the whole picture.
- A chat model without image support cannot be asked to change an attached
  picture, because Chat does not send it such a message.
- Kestral does not mark a picture as made by a model once it was downloaded. What
  the server writes into the file stays.

## Protocols and remote access

- Progress reports extend the time for a tool call only for servers Kestral
  starts itself. A call to a server over HTTP ends after 60 seconds.
- MCP consumption imports tools only, not MCP resources, prompts, or MCP Apps
  UI.
- MCP consumers support static Bearer or custom secret headers and signing in
  with OAuth. The sign-in is tested against Kestral's own conforming test
  server, not against the providers of hosted MCP servers. Client ID Metadata
  Documents, servers without protected resource metadata, client credentials,
  signed client assertions, mTLS, cookies, and signed per-request authentication
  are not implemented.
- Behind an HTTP proxy, Kestral leaves the lookup of names to that proxy. A
  sign-in provider's name that leads into the private network is then not
  noticed; addresses written as numbers still are.
- Outbound MCP uses bearer-token profiles. OAuth protected-resource and
  audience validation are not implemented.
- Backend/client split mode is single-owner and has no tenant isolation.
- Split mode is qualified between two virtual machines with Chromium, a virtual
  passkey and a scripted model, not with a physical second device, a home
  router, other browsers or a hardware passkey.
- A passkey-authenticated browser session authorizes the full owner command
  surface. There is no narrower read-only remote role; capability-scoped
  integrations must use MCP export profiles. Sessions are in-memory and a
  backend restart signs every browser out.
- Remote HTTP carries request-correlated custom-surface progress and trusted
  events through one authenticated SSE connection backed by a bounded replay
  feed. Under sustained event pressure the browser detects a sequence gap and
  refreshes authoritative state, but evicted transient progress cannot be
  reconstructed.
- The browser client is tested in desktop Chromium, in Safari on simulated
  iPhones and in Chrome on emulated Android phones. No physical iOS or Android
  device has been qualified. The checklist is in
  [Deployment modes]({{ internal_link_prefix }}{% link deployment-modes.md %}#what-has-been-checked).
- The host keeps the text streamed so far only while a send runs. A backend
  restart ends that send without a reply and marks the message as interrupted.
- Event delivery remains lossy by design for the minimized host event feed and
  does not guarantee every `run-event` or `app-data-changed` envelope reaches
  every subscriber.
- The browser client cannot browse or directly access the client machine's local
  filesystem. Browser-managed downloads remain local to that client; all File
  Broker resources and app filesystem access are server-side.

## Execution and storage

- Host-managed data contracts v1/v2 support owning-surface CRUD, equality
  queries, optional unique indexes, CAS, fixed transactions, documents, and
  generated delegated `get`/`list` capabilities. V2 also supports fixed typed
  proposal artifacts for exact collection generations, record revisions, and
  document revisions. It does not yet support delegated mutations, a general change
  feed, export/restore UI, automatic incompatible schema transformations, or
  automatic restoration from its preserved contract snapshot. Proposal replay
  and application remain frontend-owned CAS workflows; Kestral does not yet
  provide a generic host replay UI.

- Cancellation is cooperative around generic blocking handlers and approval
  operations. Provider, agent, and MCP adapters add transport or process
  deadlines, but cancellation cannot undo an external effect already started.
  A cancelled or unauthorized late result cannot commit to kernel state.
- A handler receives an invocation-scoped snapshot of its declared secrets.
  Clearing a secret prevents later invocations from resolving it but cannot
  claw the value back from work already in flight.
- Ledger appends are incremental. Recovery still loads the full ledger.
  Administration and transitions involving parked approvals rewrite the
  non-ledger projection, including the artifact collection.
- Invocation input/result bodies are digest-only in the ledger, but artifacts
  and app-owned stores still retain product content. Artifact purge covers
  the active snapshot, not copies or backups. Type retention runs on rule
  changes and host startup. There is no encrypted per-payload audit store.
- Failed app updates restore their retained source data revision automatically,
  and portable workspace import/export can restore a complete profile snapshot.
  There is still no browser for selecting and restoring one app-data revision. A code downgrade after
  an incompatible migration requires an exact publisher-declared and tested
  reverse edge; otherwise it is refused.
- Development state created before the first public release remains disposable.
  The immutable `alpha.1` fixture corpus and locked migration coordinator form
  the first public forward-migration baseline; each later release still needs an
  explicit fixture-tested step. Do not use irreplaceable data in unpublished
  development profiles.
- Full kernel-state replacement and lock behavior are tested on Windows, but a
  clean-VM sudden-power-loss fault test remains outstanding.
- macOS native credentials are not release-tested. Linux native credentials
  require an unlocked Secret Service. Credential deletion cannot
  guarantee physical erasure from storage snapshots, backups, swap, or media.
- Headless Linux without an unlocked Secret Service fails closed; there is no
  plaintext credential fallback.
- A single host kernel mutex remains a throughput limit. Background projection
  reads fail fast as `kernel busy` and reconcile later. User-triggered Chat,
  configuration, and surface operations wait on blocking workers instead of
  blocking the webview or exposing normal lock contention as an action failure.
  Managed-app backend startup and approval waits release the mutex, and
  split-mode event-driven and safety reconciliations sequence kernel projections
  to avoid manufacturing contention between their own read requests.
- Built-in provider model catalogs are snapshots of the pinned provider worker.
  **Discover models** is live only for providers whose adapters implement
  discovery, including custom Ollama and OpenAI-compatible profiles. Model
  variants are shown only when that catalog or live adapter declares them.
  Text verbosity is shown only for models whose pinned adapter exposes a real
  payload mapping; it is not inferred from model names.
- Provider egress consent is bound to the configured endpoint URL. Provider
  traffic never follows HTTP redirects, so a provider that relies on one fails
  instead of working. Local or cloud classification reads the configured host
  name; it does not pin DNS resolution or network routing.
- `npm run qualify:provider` has so far been run only with a local 2B model
  (Qwen3.5, Q8) on four CPU cores. German, a table, reading an approved file
  with a tool, cancelling and continuing worked; simple arithmetic was right in one
  of four runs. The first text appeared after 1 to 3 seconds. No paid API and no
  subscription was tested this way.
- Kestral does not display remaining ChatGPT Codex subscription quota. OpenAI
  controls account eligibility, model access, quota limits, and revocation;
  exhausted or ineligible accounts fail as provider errors.
- Local Dictation was also tried with a real Whisper model (faster-whisper,
  `small`) and synthetic German and English speech, not with a human voice.
- Chat dictation records a bounded clip only after **Dictate** and sends it to
  a granted `speech.transcribe` provider app; Kestral bundles no transcription
  or speech engine. Capture is checked automatically in
  Chromium, WebView2 and WebKitGTK, but only with synthetic microphones and a
  fake speech server: no physical microphone, no iOS Safari or Android Chrome,
  and no Firefox or macOS. WebKitGTK also offers AAC in MP4 but recorded empty
  files with it, and it writes Opus into MP4 files that FFmpeg misreads, so
  Kestral moves that Opus audio into Ogg. It can also cut or drop the last
  second, so the microphone stays open for 1.2 seconds after **Stop** when
  Kestral records that format. Sandboxed app
  surfaces have no microphone authority. A future device contract must preserve
  visible activation, cancellation, attribution, bounded retention, and
  explicit provider egress rather than widening Chat's path.
- **Read aloud** was tried with Piper 1.9.3 and one German and one English voice,
  whose output a speech recognizer understood, and in Chromium only. The
  OpenAI-compatible path was checked against a fake server. Playback on an
  iPhone, with a locked screen or in the background, was not checked, nor in the
  desktop webviews. The language is guessed from frequent words, so a very short
  message can get the wrong voice.
- Voice conversations were tried in Chromium with synthetic speech through a
  simulated microphone, faster-whisper `small` and Piper on four CPU cores. From
  the end of a sentence to the first sound took about four seconds without the
  model's own time: 1.3 to notice the pause, 2.2 to transcribe and 0.3 to start
  speaking. Interrupting a reply took 0.7 seconds, also in loud steady noise. No
  person, room, loudspeaker, phone or desktop webview was involved, so echo, other
  voices and accents are unknown. The end of speech is found by loudness alone,
  and a reply is spoken only once it is complete.
- Reading-opportunity observation is a coarse upper bound and has real blind
  spots. It cannot observe a response reached through a screen reader, a
  reader-mode view, or any path that does not scroll it through Chat's own log,
  so an accessibility user may accumulate no estimate at all while reading
  normally. Explicit marks are unaffected, and an absent estimate never implies
  unread text. Multiple windows or the remote HTTP surface showing the same
  thread each observe independently; merged time is capped by elapsed wall time
  rather than attributed to one window, so overlap stays visible as uncertainty
  instead of being split by guesswork. A crash or forced shutdown loses the
  unflushed interval — this is not crash-complete telemetry. Time is credited
  only for intervals bounded by an observer tick, so a suspended or frozen tab
  contributes nothing rather than hours.
- Chat mounts each installed message extension as its own sandboxed frame for
  every eligible assistant message in the open thread. With both a
  `message-actions` contribution and a `message-presentation` presenter
  installed, a long thread runs two frames per completed response, each with
  its own surface binding and context validation. There is no virtualization
  or shared frame yet, so long threads cost proportionally more memory and
  startup work.
- Routine budgets apply to each routine separately. The only limit shared by
  a holder's routines is a fixed cap of eight active routine Runs. Several
  routines for one identity can together exceed any single routine's rolling,
  child Run or failure budget.
- An agent's working state lives only in its worker. If Kestral restarts while
  an agent in a routine waits for an approval, the waiting step can still be
  allowed and runs once, but the agent does not continue from there. Requests
  for tools of a connected tool server end with the restart.
- Notifications from routines were tested in Chromium with a stand-in for the push
  service of the browser's vendor: subscription, encryption, display, the link to
  the run, repetition and sign-out. **No real push service, phone, locked screen,
  iOS home-screen app or ntfy server has been checked.** Kestral only learns that a
  service accepted a message, not that a device showed it.
- The Kestral desktop window has no system notifications of its own. Use a browser
  or ntfy.
- An approved routine step must finish before the deadline shown in the inbox.
  A step allowed shortly before it can be cut off, and an external effect
  already started cannot be undone.
- **Long chats**: all sizes are estimates, and for many own servers Kestral does not
  know what the model takes. Older messages are not searched for what fits a question;
  they are summarized, pinned or left out. In one measurement with a local 2B model
  and a made-up chat of 38 messages, the model knew none of eight early facts without
  older messages, seven with a summary (11 % more tokens sent) and eight with the whole chat (57 %
  more). No larger or paid model was measured. A chat with an agent engine is
  fitted by the tools of Chat; what the agent adds is not counted.
- **Usage and budgets**: counts are what a provider reports. They were compared only
  with a scripted server, not with the bill of a paid provider.
  Prices come from the pinned model catalog and can be out of date. Remaining quota is
  not shown for any provider. A budget is checked before a request, so it can be
  exceeded by requests in progress.
- **Chat import** was tried with made-up conversations in the shape of ChatGPT and
  Claude exports, not with a real export. The providers do not document the format
  and can change it; a chat that cannot be read is named, not guessed. Search and
  every new message work on one file with all chats. Writing such a file with 50 MB
  of text took about 0.15 seconds in a measurement.

## Intentionally absent

Kestral is not an LLM provider, agent engine, chat runtime, workflow engine, or
general multi-user server. It is also not an IDE, hosted service, or model
runtime. Default-installed Chat remains an ordinary app. Those behaviors remain
in apps or external services rather than becoming privileged kernel features.
