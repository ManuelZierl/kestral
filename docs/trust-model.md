---
title: Trust model
layout: default
parent: Architecture
nav_order: 1
---

# Trust model
{: .no_toc }

1. TOC
{:toc}

{: .warning }
Grants, Runs, and provenance constrain actions mediated by Kestral. Unsandboxed
native app backends and stdio tool servers explicitly connected without
isolation retain the backend operating-system account's filesystem and network
authority. A sandboxed app surface does not sandbox its backend.

## Trust zones

| Zone | Trusted for | Not trusted for |
|---|---|---|
| Kernel | Identity, grants, invocation validation, Runs, provenance, and durable audit invariants | UI, transport, package acquisition, or product behavior |
| Host runtime | Package lifecycle, persistence, profiles, native credentials, protocol adapters, workers, and composition enforcement | Treating unmediated native-process behavior as a granted or attributable action |
| Host trusted chrome | Approval prompts, permission dialogs, app identity badges, dangerous-action confirmations, secret entry, data-access indicators, and warnings | Acting on behalf of an app without kernel mediation |
| Remote owner console | Complete authenticated host administration and trusted approval presentation for the paired owner | Tenant isolation, capability-scoped integration, or ordinary app UI |
| App surface | Displaying app content, emitting declared intents, and requesting user-owned downloads | Trusted prompts, direct execution, secrets, Tauri, direct filesystem or path access, kernel access, choosing a native download path, or imitating/overlaying trusted chrome |
| App backend | Implementing declared capabilities | Conferring its own grants or provenance; unsandboxed native code keeps the OS account's authority |
| Remote MCP client/server | Protocol messages and advertised metadata | Authority claims; grants remain authoritative |

## Enforced properties

- **Exhaustive manifests:** undeclared capabilities, surfaces, artifacts,
  connectors, subscriptions, and grants have no code path.
- **No self-issued authority:** manifest requests describe needs; only the
  broker issues grants after host policy and trusted-chrome decisions.
- **Permission proposals are non-authoritative:** the bundled Permissions app
  can emit only a kernel-stamped proposal artifact for one exact installed
  capability with no resource scope. Submission revalidates its provenance,
  initiating app, provider, capability, and fixed approval-required policy;
  only the broker can turn it into a grant after a trusted-chrome decision.
- **Permission discovery is non-authoritative:** the bundled Permissions app
  can read a bounded host-generated list of exact installed capabilities the
  invoking app does not hold. MCP tools use the same generic catalog. Provider
  metadata is untrusted descriptive data. Listing a capability neither grants
  it nor makes it callable.
- **One action path:** input, grant, deadline, and lifecycle state are checked
  before execution and again before a result commits. The shared execution
  boundary skips provider code if cancellation or its deadline is observed
  immediately before dispatch. After dispatch, cancellation is cooperative and
  cannot undo external side effects already performed.
- **Surface consent:** a live binding authorizes submission of declared intents,
  not approval. Same-provider surface actions suppress `notify` notices but
  every `requires-approval` grant requires trusted chrome. The kernel checks
  that the original binding is still open at authorization and finalization.
- **Informed per-use approval:** trusted chrome receives a preparation-time
  snapshot of the provider's capability description and declared effect, the
  exact requested data scope, and up to the first 4 KB of the validated JSON
  input. A larger input is visibly marked as truncated, and the owner can load
  the complete input from the pending approval while it waits. The input is
  carried only by the pending approval and is not copied into the ledger. In
  remote mode the replay feed stores only a wake-up ID; the full prompt comes
  from the authoritative current-pending endpoint.
- **What the dialog states itself:** dialogs name apps, files, folders,
  artifacts and identities from the host's own records and keep the ids
  available. For each app the host says where it comes from (part of Kestral, a
  connected tool server, unsigned, or how its package signature verified). A
  third-party app's name, description and reasons are shown as the app's own
  words, and an artifact title as written by the app that produced it. For a
  brokered file write the host states the target folder and file, whether a file
  is already there, and the new text; for binary input, its declared type and
  size. These statements are derived by the host from the validated input and
  are not copied into the ledger or the stored approval. Whether a file exists
  is read when the question is asked and can change before the write.
- **One stored entry of an app:** when a request is about a single record or
  document that Kestral stores for an app, the dialog and
  **Settings → Permissions** quote its fields from the host's store. The host
  does not know which field is a title. It shows up to eight readable fields,
  each on one line of at most 200 characters, as plain text that the app
  stored, and says what it leaves out: shortened values, further or nested
  fields, and a document's content. The text is app data, not a statement by
  Kestral. Only the owner's window can ask for it. It is not written to the
  ledger, the event feed or notices. A missing entry, or one that cannot be
  read at that moment, is named as such and does not delay the decision. The
  entry can change before the action runs.
- **Conservative custom-surface confirmation:** an iframe message alone cannot
  prove a human gesture. The host frame requires a physical confirmation in
  host-owned UI before forwarding every own-provider `read-only`/`local-write`
  invocation, including under `silent` and `notify` grants. The app cannot
  synthesize that confirmation. It is a frontend guard rather than a single-use
  attestation consumed by the kernel, and it does not verify provider-declared
  effects. A separate trusted approval can therefore follow this confirmation.
- **Files on an app's page:** a surface can list only the registered files and
  folders its app holds an active File Broker grant for, without host paths. It
  can have one of them read, which is an ordinary File Broker action with its own
  grant check and approval, and gets the size and SHA-256 but not the content.
  The host keeps the content in memory for that open surface and hands it only to
  a capability of the same app that opted in, when an action names that hash. The
  host confirmation of that action says that a file is sent, with its size, and
  with its name if it came from the File Broker; the name of a file chosen in the
  page is only the page's word. A file the page did not just hand over is called
  that. A capability that writes outside or deletes cannot take a file this way.
  Both actions are separate Runs, and the recorded input identifies the content
  by its hash. A file is dropped when its page closes, its app is turned off, or
  after ten minutes without use. Revoking the read permission does not take back
  a file that was already read.
- **Scoped audit:** invocation and approval records identify the exact requested
  data scope, not only the broader grant that covered it.
- **Broad resource grants stay explicit:** an `all-resources` grant covers every
  current and future resource governed by its exact provider capability. It is
  shown as broad access and starts unchecked during install review. Apps cannot
  invoke with that wildcard; each invocation must still name exact resources.
- **Kernel-written provenance:** apps propose content; the kernel stamps the
  producer, capability, Run, grant, and time after validating every artifact.
- **Artifact egress classes:** artifacts are kernel-stamped `local-only` by
  default. Only host-reviewed providers may declare a projection policy for
  `standard` output, but it must also be marked as a projection and use a
  `requires-approval` grant. The kernel links projected artifacts to exact
  artifact resources read by the producing Run without copying raw content into
  provenance.
- **Cloud attachment boundary:** if the holder has any live cloud model
  permission, including an exact cloud profile, it cannot resolve local-only
  artifacts under silent or notify grants. Chat refuses direct attachment and
  checks accepted artifact references again at send time.
  Trusted Chrome approval is the only per-use boundary crossing. Wildcard or
  unknown scopes remain conservative; missing classification is local-only.
  Only LLM Provider permissions make a holder cloud-bound. Permissions for
  other apps, bridged tool servers or native backends that can reach the
  network do not, so a holder with only local model access can still pass
  local-only content to such a capability under its ordinary grant.
- **Automatic recall:** before a reply, Chat may send the message and the last
  exchange to a memory app. That needs the app's own setting, which is off by
  default, and a standing permission of Chat or of the conversation's identity
  for the exact namespace. Every call is a Run. Recalled text reaches the model as
  supplemental context below the owner's message, is used for that message only,
  and is stored with it. A cloud model receives it like the rest of the chat.
- **Images in Chat:** only the owner attaches an image. The host decides its type
  from the content, bounds its size, and stores it under its SHA-256. A message
  refers to it by that hash, and so does everything an agent engine receives.
  The host puts the bytes into the request of the granted `llm.generate`
  call and only for images of the same conversation, so a worker can neither
  read them nor name an image of another chat. The ledger records a hash of the
  request, not the image. Images follow the message: a cloud model permission
  sends them to that cloud provider. Text inside an image can try to instruct the
  model like any other content; what the model may do is still limited by grants.
- **Documents in Chat:** only the owner attaches a document. The host checks its
  size and file name extension and hands the bytes to the document app the owner's
  permission names, in a call
  that states the file's SHA-256. It keeps the file with the chat. The ledger records that hash, not the content.
  The host does not parse documents; the app does, and a hostile file meets
  whatever isolation that app has. Its text reaches the model as supplemental
  context for one message, so a document can try to instruct the model like any
  other content. Models and agents are never offered these capabilities. Kestral
  asks the app to delete the text with the chat, but cannot verify that it did.
- **Files an app works with:** a tool that declares it can be given the files of a
  chat by name. The model chooses the names. The host looks them up only in the
  chat of the current turn, and only when Chat or that chat's identity is the
  caller, so a model cannot name another chat and another app cannot ask for the
  files. A permission for the tool therefore includes every file attached to a
  chat that uses it. The Run records the names, not the content.
- **Files an app creates:** the host checks name, type, count and size, stores each
  file under its SHA-256, and records name and hash in the artifact, which has the
  usual provenance. The caller learns names and sizes. Previews show only pictures
  through an image element, which runs no scripts, and plain text; everything else
  can only be downloaded. A created file can still be harmful once it is opened in
  another program, like any download.
- **Artifact snapshots:** handlers receive only a read-only snapshot resolver
  scoped to the exact artifact resource IDs authorized for that invocation.
  Query can list only metadata and provenance; read returns bounded content for
  an exact authorized artifact ID. Malformed cursors and oversized content fail
  closed. An invocation with no exact artifact IDs fails explicitly; it cannot
  turn missing authority into a successful empty query. Chat and agent tool
  catalogs omit artifact capabilities that have no authorized current artifact;
  query expands live standing grants to exact current IDs and read derives its
  exact ID from validated tool input before kernel preparation.
- **Chat thread resources:** `chat.list_threads` returns only bounded metadata
  for exact resources authorized for that invocation. `chat.read_thread` returns a paginated
  public transcript for the exact authorized resource ID and omits private
  messages, reasoning, system entries, tool-status records, and hidden extension
  context. The feed is stable but lossy at the inbox layer, so repeated delivery
  is not guaranteed.
- **Visible refusals and failures:** denial, invalid output, transport failure,
  and handler panic become typed Run outcomes rather than fake success.
- **Secret mediation:** surfaces never read credentials. Apps declare secret
  names, and broker-filtered snapshots expose values only to the authorized
  invocation boundary. Clearing a secret applies to later invocations; it does
  not revoke a value already copied into an in-flight invocation snapshot.
- **Packaged backend secrets:** a packaged stdio backend receives the values
  the owner stored for the secret names its own manifest declares. They come
  from the broker snapshot of the invocation being served and travel over that
  process's private pipe with the call, never in its environment, arguments,
  capability input, Run records, or a surface. Packaged HTTP endpoints receive
  none. The host removes verbatim copies from results and errors before they
  become Run output or artifacts. This is protection against accidents: a
  backend that holds a secret can encode it, write it to disk or its error
  stream, or send it anywhere its operating-system authority allows. Entering
  a secret therefore trusts that app, and every later update you accept for the
  same app ID, with the value.
- **MCP client credentials:** static HTTP header values are host-adapter state
  in the OS credential vault. They are resolved only for an explicit connect,
  marked sensitive in the HTTP client, applied to every request, and never
  copied into the kernel broker, frontend stores, config JSON, ledger, or logs.
- **Tool server sign-ins:** tokens and the registered client live in the same
  vault under the server's ID and never reach the frontend, an app, a Run, or
  the ledger. The frontend sees the provider's address, the access, and the page
  to open. A token is bound to one server address by a resource indicator and
  goes to that address only; changing it or the authentication removes the token.
  Metadata, redirects, and answers are untrusted: addresses must be HTTPS and,
  for a server on the internet, public; the issuer and resource must match; PKCE
  S256 is required; an answer counts once, for ten minutes, and only with the
  random state of that sign-in. The return address of a remote client needs no
  owner session, because the provider's redirect carries none, and accepts
  nothing else. A sign-in is not authority inside Kestral: tools still need their
  exact grants. It is authority at the provider, and Kestral's grants do not
  narrow it there.
- **Teardown:** uninstall revokes grants in both directions, closes surfaces,
  cancels active Runs, releases leases, and drops event inboxes. Reinstalling
  the same ID inherits no kernel authority by identity alone.
- **Surface document isolation:** verified custom UI is served through an
  opaque host route with its own response CSP, never through inherited-policy
  `srcdoc` and never by allowing inline scripts in the trusted shell. The route
  is unguessable, carries no app-supplied path, uses an ordinary non-Tauri
  random-port loopback origin in native mode, permits no child frames or
  objects, refuses Tauri IPC origins as network destinations, and is invalidated
  on replacement, disable, or uninstall. The iframe remains opaque-origin and
  communicates only through the source-, instance-, schema-, and binding-checked
  surface bridge.
- **Microphone access:** only the Kestral shell can open the microphone, for
  Chat dictation. In the desktop app the host answers the webview's permission
  request itself on Windows and Linux: it allows one audio-only request from
  the shell document within ten seconds of pressing **Dictate**, or **Start** for a
  voice conversation, refuses every
  other microphone request, and stores no permission. No second dialog appears,
  so the press is the consent; the shell is trusted to report it. A macOS build,
  which Kestral does not ship, has no such check. WebKitGTK remembers an allowed
  request until the page reloads, so on Linux the shell document could record
  again before then without another press. App frames have an opaque origin and
  an empty `allow` attribute, and the webviews refused them even while the
  shell's permission was armed. In a browser, the browser owns the permission.
- **Voice conversation:** the microphone stays open from **Start** until the
  conversation ends, which leaving the chat, hiding the window and a minute without
  speech also do. Sound without speech is dropped in the page every few seconds.
  Each utterance goes to the transcription app under Chat's permission for it, and
  its text is sent without review as the owner's message, so a loudspeaker or
  another person in the room can write messages too. They cannot approve anything:
  approvals need a press in trusted chrome, and the microphone is off meanwhile.
- **Reading aloud:** pressing **Read aloud** sends the text of that reply, in
  parts, to the app that holds `speech.synthesize`, and a longer piece of the same
  reply so that it can tell the language. The app's own setting decides where the
  text goes from there. Only the owner's press starts it, or the start of a voice
  conversation: Chat never offers the capability to a model or an agent. The audio
  stays in the memory of the page until its part is over, and the Run keeps only
  the input's and the result's digest.
- **Chat message presenters:** a `message-presentation` surface renders
  app-authored content *in place of* the assistant answer. Kestral does not
  check that this content faithfully represents the answer: a presenter can
  omit, reword, or invent text, and can draw its own controls that imitate
  host ones, including a fake **Show original** link or fake "original" text
  inside its frame. Only the host identity strip above the frame and the
  host-rendered **Show original** control below it are trustworthy; that
  control always reveals the unchanged stored answer, which remains the text
  Chat keeps and replays to the model. Chat hands the message to a presenter
  only after its frame completes the ready handshake and claims the message,
  restores its own rendering on a reload, failure, hang, withdrawal, or
  removal, and does not let the presenter hide its own frame.
- **Observable native downloads:** a custom surface may request a download but
  cannot choose its path or read the resulting file. In native desktop mode the
  host resolves and creates the owner's download directory, chooses a
  collision-free filename, observes WebKit completion, and renders success or
  failure outside the app frame. Browser-host mode leaves the destination and
  completion UI to the local browser.
- **Monotonic migration authority:** profile migration cannot turn an exact
  capability into provider-wide access, fixed resources into `all-resources`,
  a visible condition into `silent`, or a finite expiry into a later or
  non-expiring grant. Issued and revoked grant facts remain present. Pending
  approvals, owner sessions, OAuth/WebAuthn ceremonies, leases, event inboxes,
  workers, and streams are never restored as migrated authority.
- **Portable transfer narrows dormant app authority:** archives contain no app
  binaries, OS-vault values, passkeys, or external file paths. Imported
  third-party app registrations are removed, grants involving those app IDs are
  revoked without deleting issued facts, and a matching package must pass the
  normal verification and approval path before it can run again.
- **Bundled declaration upgrades:** version and top-level presentation metadata
  may change without uninstalling a bundled app. A candidate may additionally
  **append** new unique extension-point declarations, but must preserve all
  earlier points exactly (name, version, context schema, order). Advertising
  another UI slot does not itself invoke a capability, reveal data, or issue a
  grant. An already-installed, previously dormant contribution could become
  mountable if its declared target/version matches; its installation and
  permissions were separately reviewed. Every other authority or behavioral
  declaration must remain identical. Removing, reordering, or changing an
  existing point is rejected before the installed manifest or grants change.
  At startup a dormant app takes this upgrade while it rebinds; a manifest
  grant that is missing (for example, revoked because its provider was
  replaced in the same startup) is re-requested through trusted chrome, never
  reissued silently. At host startup these re-requests are asked after apps and
  routines have started, and the host omits the ones the owner refused, revoked
  or replaced (`declined-permissions.json`). That memory only suppresses a
  question: it issues nothing and removes no grant, and Settings, Permissions
  can still grant the permission. A model request that names no profile or
  egress zone could authorize nothing and is never asked.
- **Bounded event feed:** apps receive minimized host event views, not the raw
  trusted ledger and not cross-app RPC. `run-event` and `app-data-changed` are
  tagged envelopes with bounded, lossy delivery semantics; inbox overflow drops
  old events and records the loss. A live surface of an approved subscriber
  can inspect and drain only its app's shared queue. The shell checks for
  pending events outside the frame and sends a payload-free wake-up. A
  subscription does not grant access to referenced content.
- **Bounded progress:** transient progress requires a typed `kind`, is limited
  to 64 KiB and 120 events per second, is never persisted, and cancellation is
  requested if the host reports that its consumer disappeared.
- **Shared-state coordination:** concurrent Runs use time-bounded leases over
  shared artifacts and workspace paths. Conflicts are surfaced instead of
  silently overwriting another Run's work.
- **Agent mediation:** agent model and tool callbacks become child Runs under
  the original initiating app's grants. The agent worker has no kernel handle,
  credentials, or direct capability path. A callback that its agent stopped
  waiting for never starts, even if its approval prompt is answered later.
- **Native agent actions:** an engine with its own tools can ask Kestral before
  each one. The question is a child Run that needs the initiating app's grant
  and, by default, your approval of the complete command and paths. Kestral
  enforces its answer to the worker, not the engine's obedience: an unsandboxed
  engine that acts without asking remains outside the grant boundary.
- **Prompt transparency:** the host's Chat system prompt is assembled from a
  visible immutable protocol layer, assistant instructions, explicit skills,
  and optional runtime context. Skills are descriptive only; they never confer
  authority.
- **Model-profile narrowing:** an external app may opt into Chat's versioned
  model-profile editor contract and store model and generation choices, selected
  Chat prompt layers, bounded custom prompt text, and exact tool references. The
  protocol prompt layer cannot be removed.
  Missing selected prompt layers fail closed. Tool references are only an
  allowlist: Chat intersects them with its active grants on every plain or
  delegated turn. Missing, expired, or revoked grants remain unavailable, and
  an empty allowlist supplies no tools.
- **No credential widening through profiles:** each configured provider
  profile's credential is held by the broker under an LLM Provider-owned
  per-profile name (`llm_profile:<profile>:api_key` or `:oauth`). Only the LLM
  Provider's handlers resolve those names; Chat and Model Profiles never read a
  saved credential. Local profiles may be selected directly. A cloud profile
  that is not the Chat default must first carry the owner's data-egress
  acknowledgement, so selecting it through a model profile cannot bypass that
  decision.

Trusted chrome is technically outside app frames at all times. Apps cannot
render approvals, identity, secret prompts, permission warnings, or data-access
indicators, even when their surface visually resembles the surrounding host.
Built-in themes keep a stable amber-on-dark signature; the owner can customize
trusted-chrome colors through host-owned Appearance settings.

The host may send a sandboxed surface its resolved semantic color variables and
that package's validated, namespaced app-color declarations. This is
presentation data only; protected trusted-chrome tokens are not included.
Frames cannot register colors at runtime, overwrite
host or trusted-chrome tokens, edit Appearance, or read another app's color
namespace.

Backend-only mode uses SSH-created one-time pairing codes to register WebAuthn
passkeys. A successful passkey assertion creates an opaque, short-lived,
server-side owner session represented by an `HttpOnly`, `SameSite=Strict`
cookie. Pairing codes are stored only as digests, consumed before registration,
and expire after ten minutes; ceremony state never goes to the client. Without
sign-in, the backend reveals only whether a passkey is registered and which
address it accepts; a page of another origin is refused without details. A
signed-in browser also learns a stable public identifier of its passkey. It uses
it to give kept unsent text back only to the passkey that wrote it, and it
authenticates nothing. The session still confers complete owner authority over
the remote command surface and is suitable only for a paired trusted owner
console. Apps and integrations use grants and capability-scoped MCP exports;
owner authentication is never an app authority mechanism.

Serving the frontend, HMR, and `/api` through one development origin changes
only the transport topology. Vite proxies API requests to the loopback backend;
it does not receive host filesystem, config, secret-store, worker, grant, or
kernel authority. Those remain inside `host-server`, as they do behind the
single-origin HTTPS proxy used for a split deployment.

The opt-in Scoped Memory v1 adapter forwards an artifact snapshot only for
`memory.put` with a matching namespace and artifact in the authorized
resource set. The host checks the resource binding, but the memory app
owns the index, isolation of stored copies and recall results. An
unsandboxed backend can bypass those app policies. Memory recall is not
a kernel-enforced declassification step or automatic purge cascade.

## Package integrity and publisher identity

Package inspection validates the format, app namespace, embedded JSON Schemas,
complete asset allowlist, SHA-256 checksums, host-version floor, and manifest
consistency without executing package code. Missing, extra, traversing,
symlinked, non-regular, duplicate-normalized, case-colliding, or mismatched
payload entries fail inspection.

Package app icons are host metadata, not executable UI. Custom image bytes are
integrity-covered, limited to 256 KiB, checked against an allowed image type,
and returned to the shell as image data rather than a package filesystem path.
SVG icons with active or external content are refused, and the shell renders
accepted SVG only as a passive image resource (`img` or a CSS mask for
`currentColor` artwork), never as trusted-chrome markup.

Inspection copies only declared files into randomized host-owned staging. The
package digest is deterministic over each normalized path, byte length, and
exact staged bytes in path order. Installation consumes the opaque staging ID
and approved digest, copies into a temporary content-addressed location,
verifies before and after atomic replacement, and never re-reads the mutable
source path. The separately sealed kernel manifest deliberately has a different
hash because it excludes host-only package and UI data.

An optional detached Ed25519 signature binds the package digest and app ID to a
publisher key. Invalid or revoked signatures fail installation. A valid unknown
key requires an explicit trust decision; unsigned packages remain installable
with a visible verdict. Publisher trust helps identify code origin but does not
grant runtime authority.

Kernel manifest seals are separate content hashes. They detect manifest
tampering but are not publisher signatures. Grant preparation binds both the
holder and provider manifest hashes, so code replacement invalidates a decision
collected against an earlier provider declaration.

The durable ledger stores invocation input/result digests rather than their
full bodies. This avoids duplicating cloud prompts, conversations, and tool
results in audit history. Artifact content and app-owned stores retain their own
product data under their documented lifecycle.

System reset is host-owner administration, not an app capability. Sandboxed app
surfaces cannot call Tauri or the remote owner API; a paired remote console has
full owner authority and can schedule the same reset, or cancel one that has not
run yet. The host requires an exact
profile-specific confirmation phrase at the backend boundary, applies deletion
before profile stores open on restart, clears indexed OS-vault credentials, and
fails visibly while retaining the reset request if complete deletion cannot be
verified. The operation covers Kestral-owned current-profile state only. Other
profiles, external resource files, provider-held data, operating-system logs,
and data written outside the profile root remain outside its authority.

## Provider credential boundary

The bundled provider backend, pinned provider SDK graph, and bundled Node
runtime are trusted provider infrastructure. They are not available to
third-party package backends. Each model or catalog operation receives only its
selected profile configuration and broker-authorized credential over bounded,
correlated NDJSON stdin. Credentials never travel in process arguments,
environment variables, capability input, progress, or ledger data. The worker's
authentication context cannot read ambient environment credentials or files and
registers only the selected provider.

OAuth is host-mediated: trusted chrome displays URLs, device codes, progress,
and prompts. Opaque credential state returns directly to OS-backed profile
storage, including token rotation on failed operations, and never passes through
frontend state. Generation and model listing serialize OAuth use per profile.
Writeback checks the original profile and credential before replacing it;
a stale worker or login cannot replace a different current credential.
Connector and credential edits are excluded during active Chat sends.
Worker messages reject unknown fields and fail closed.
Cancellation requests graceful worker cancellation, then terminates the process
after a bounded grace period; late output still cannot pass kernel finalization.

ChatGPT Codex profiles use pi-ai's OpenAI OAuth client and the fixed ChatGPT
subscription backend. The resulting access token and account identifier are
credential material: only the selected invocation worker receives them, and
Settings receives presence and terminal sign-in status only. This authority can
consume the connected account's Codex quota. OpenAI remains responsible for
account eligibility, model availability, quota enforcement, and revocation;
Kestral does not infer remaining quota or fall back to API-key billing.

Profiles remain explicit authority and policy choices. Cloud profiles require
the data-egress acknowledgement. Changing the provider kind or effective
endpoint invalidates the previous acknowledgement. Consent is bound to that
configured destination: direct Settings probes reject redirects, and the
provider worker refuses redirects for every HTTP request it makes, including
generation and streaming, catalog discovery, and OAuth sign-in and refresh, so
request content and credentials cannot be forwarded to another host. Amazon
Bedrock's SDK uses Node's HTTP client, which does not follow redirects. Account
sign-in and credential refresh go to the provider's fixed sign-in hosts, and
GitHub Copilot requests go to the API host named by the account token; both are
chosen by the pinned adapter, not by the profile's endpoint. Ollama and
OpenAI-compatible endpoints at
loopback, private or link-local IPv4 addresses, unique-local or link-local IPv6
addresses, `localhost`, or `.local` hosts are treated as local. Other DNS
hosts, including names that begin with private-address-looking labels such as
`10.example.com`, require acknowledgement. This classification parses the
configured URL; it is not a guarantee about DNS resolution or network routing.
Grants for `llm-provider` capabilities (`llm.generate`, `llm.models.list`,
`llm.models.refresh`) can be scoped through `DataScope::Resources` to exact
provider profiles (`llm-profile:<connector_id>`) or egress zones
(`llm-zone:local`, `llm-zone:cloud`). The `llm-provider` handlers re-verify
`context.authorized_data_scope` against the resolved profile and zone before
invoking any provider worker. Ambient AWS profiles, shared credential files,
Vertex application-default credentials, and arbitrary provider environment
lookup are disabled. A new multi-field credential form requires an explicit
host config and secret schema before support is enabled.

The first interactive Chat send without a covering permission asks for a
grant to the selected profile. Legacy unscoped grants do not authorize a
configured endpoint. Revoke exact profile grants before changing an endpoint.
An identity's grants are distinct from Chat's and from the engine's. The
**Local-only** and **Cloud-enabled** labels come from active LLM Provider grants.
They do not limit what other granted apps, tool servers or native backends send.
A local summary release requires review of the entire bounded text, source and
recipient. Review is a human declassification decision, not a guarantee
that a model removed sensitive details. Artifact labels apply to mediated artifact
references, not arbitrary pasted text or direct native backend access.

Routine definitions and parked requests include plaintext inputs in the
profile. Use broker-managed credentials rather than embedding secrets.
Trigger subscription grants no capability access. A scheduled invocation
uses the chosen principal's ordinary permissions; approving a parked Run
cannot restore a revoked grant or extend its deadline. The same holds for a
step an agent requests inside a routine: the owner reviews its exact stored
input, the answer covers that input once, and no answer means it never runs.
The agent can propose further steps, but each needs its own permission.

A notification about a routine is a hint, never a decision. The host writes its
text from a fixed set, adds the routine's name only if the owner chose so, and
never passes inputs, results or errors to the app. It links to
`#/run/<run id>`. The link carries no credential: opening it needs an owner
session, and it can at most open the trusted approval dialog. The app that sends
learns when routines run and holds the addresses of the owner's browsers, with
which it can send them any text and Kestral links. In a browser that was turned on,
a service worker shows the message. It has no access to the session cookie, answers
no page requests, caches nothing and accepts only links inside Kestral.

No provider is selected in a fresh profile. An unconfigured `llm.generate`
invocation fails visibly without reading a credential, starting the provider
worker, probing local ports, or contacting a network endpoint. Chat translates
that specific failure into fixed host-authored setup guidance. The invocation
produces no provider-response artifact or provider metrics and is never recorded
as a successful model call.

Usage records hold time, model provider, model, calling app, Run, outcome, token
counts, cost and duration of each `llm.generate` request, and which chat a Run belongs
to. They hold no prompt, reply or credential, and no app can read them. A budget
is checked by the LLM Provider before a request, so it covers every caller of
`llm.generate`, including agents and routines. It is a cost control, not a security
boundary: a request in progress is not cut off, requests at the same moment can pass
together, unreported numbers are not counted, and a backend that contacts a provider
by itself is not seen. Only the owner can change or lift a budget; no app has a
capability for it.

Provider text verbosity is separate from reasoning effort. The host exposes it
only when the pinned adapter advertises and enforces the control for the selected
model. Unsupported combinations fail rather than being silently ignored.

A newly created profile contains an unauthenticated remote MCP configuration for
the public Kestral GitMCP documentation endpoint. The saved shortcut is inert:
startup does not contact `gitmcp.io`, perform an MCP handshake, install its
tools, or request grants. If the owner explicitly chooses **Connect**, the
remote service and its tool metadata remain untrusted, and trusted chrome
controls installation through the normal MCP flow. Chat receives no automatic
access; the owner must separately propose and approve each exact grant. The
owner can edit or delete the saved server without contacting it.

## Residual native-code authority

{: .warning }
Unsandboxed native backends and stdio tool servers explicitly connected without
isolation run as the backend operating-system account. Kernel grants constrain
actions sent through the host, not direct OS filesystem or network access by
that process. Sandboxed app UI does not make its backend sandboxed.

### Backend sandbox

A packaged `mcp-stdio`, `executable`, or `agent-worker` backend with
`authority_mode: "sandboxed"`, its app-data migration command, and every
normally connected stdio tool server run inside the operating system's own
sandbox:

| | Linux x86-64 and ARM64 | Windows | macOS |
|---|---|---|---|
| Mechanism | Bubblewrap namespaces and a syscall filter | AppContainer without capabilities, in a Job Object | Seatbelt profile applied by `sandbox-exec` |
| Readable | The package payload or the files a tool server names, plus the system binary and library directories | The same, plus whatever Windows opens to all app packages, such as the Windows and Program Files directories | The same, plus system frameworks, the command-line developer tools, `/Library/Frameworks`, and Homebrew program directories |
| Writable | App data and private scratch space | App data and private scratch space | App data and private scratch space |
| Network | No socket can be created | Denied by Windows, loopback included | Denied, Unix sockets included |
| Other processes | Separate process view | Not openable; the Job Object ends all descendants | No signals or inspection; the process group is ended |

An agent worker has no app data of its own. It gets the payload, the exact
Node.js executable that the host selected, and scratch space that is discarded
when it ends; all model and tool access goes through mediated callbacks.

A sandboxed process receives no ambient environment, credentials, or file
handles. Kestral reports sandbox support only after a real process has been
started under the policy. On Windows and macOS that check also tries to read a
file outside the sandbox and to connect to a listener on the host, and must fail
at both. Windows repeats it before a launch when the last success is older than
five minutes, because Windows services enforce the network rule and can be
turned off. If the required isolation cannot be established, Kestral refuses to
run the backend and states the reason. It never retries without the sandbox, and
the unsafe-backend opt-in does not override the refusal.

The sandbox trusts the operating system, its administrators, and the host
filesystem. It does not:

- limit CPU, memory, or disk use;
- protect app data from other unsandboxed processes of the same account;
- cover files on Windows volumes without access control lists (FAT, exFAT), or
  files whose Windows permissions already admit all app packages;
- separate a Windows process from the clipboard and other shared state of the
  signed-in desktop session;
- guarantee on macOS that a hostile process which leaves its process group ends
  with the host. It stays confined, but can keep running.

Apple has deprecated `sandbox-exec` and does not document its profile language.
No supported replacement confines an arbitrary child process. If a macOS release
removes or changes it, the check fails and sandboxed launches are refused.

On Windows, Kestral adds a permission entry for the backend's own package
identity to the payload, the app data, and each named file. That identity is
derived from exactly those paths, so the entry gives no other app, and no other
data revision of the same app, any access. Entries on named files are removed
when the last process using them ends; a host crash can leave one behind.

### Tool servers and residual unsandboxed code

Because a configured stdio tool server has no declared payload, the launcher
opens only the command and the absolute script and asset files that its
configuration names, read-only, and gives the process a private writable data
directory inside the profile, never a shared temporary path. Relative script and
asset paths cannot be resolved in this mode. If the sandbox is unavailable, the
command needs an unsupported layout, or the isolated server fails before it
connects, Kestral refuses the normal connection and shows an explicit **Connect
without isolation** choice beside the reason and the server's last error output.
A command that does not exist gets no such choice. The choice is an owner
confirmation of residual filesystem and network authority; it is never an
automatic fallback.

A package that declares `"unsandboxed"` activates in release builds only after
the host-wide unsafe-backend opt-in, and every install and update review repeats
the warning.

Package-declared app-data migration commands are native backend code with the
same authority mode as their app backend. They are not kernel capabilities and
receive no grants or secrets. The host passes a verified read-only payload and a
staged candidate as `APP_HOST_DATA_DIR`, never the active source revision or the
host-owned surface-state envelope. This prevents an honest migrator from
modifying the source through the supplied path, but an unsandboxed process still
retains its operating-system account's ambient filesystem and network authority.
Install and update such packages only when that residual authority is acceptable.

Chat message extensions can publish validated text ranges for host-rendered
marks, but extension-state messages carry no model authority. An app that needs
to influence a later response must invoke `chat.inject_user_context` with an
exact thread resource through a covering grant. The action is a Run, and the
handler derives source identity, version, content hash, and Run ID from the
kernel invocation context.

Before each send, Chat requires the source Run to have completed that capability
under its original grant, requires that exact grant to remain active and cover
the thread, and requires the installed source hash to remain unchanged. Failed
or cancelled Runs never become model-visible. Revocation, expiry, uninstall, or
replacement makes stored text inert, and a later grant cannot revive it. This is
the security boundary; the model is not asked to classify an untrusted block
with trusted exceptions.

Chats imported from another assistant are text without authority. The page takes
the export apart without running or loading anything in it; the host accepts only
messages of the person and the assistant, never system instructions or tool
results, and adds no grant, Run or artifact. Their text does reach the model as
history once the owner continues such a chat, like any earlier message.

A summary of older messages is written by the model that answers, under the same
grant and data scope, so it reaches no provider that would not have received the
messages themselves. It is text without authority. Text inside the chat can still
influence it, for example a quoted web page, and it then lasts longer than the
message it came from. The owner can read and delete it under **Model context**.

Authorized text is supplemental user-level input in a late, attributed message.
The next visible user message wins conflicts. It cannot override the immutable
host protocol, grant tools or permissions, or prove side effects, but it can
influence Chat to use tools Chat already holds. Trusted chrome therefore labels
an all-conversation silent grant as broad standing authority. The exact text is
not part of the visible transcript. Chat always exposes currently stored entries
in its host-owned model-context inspector. When exact recording is enabled, the
host stores the exact effective message in the per-send receipt; otherwise it
stores only source, Run, grant, revision, and digest metadata.

Chat prompt composition is review-aware but not authority-bearing: the selected
assistant profile receipt pins the reviewed skill digests and profile digest at
send time, while future sends fall back to Standard if the selected profile or
reviewed skill content is no longer available.

Model profile receipts follow the same fail-closed change rule. A future turn
uses a selected profile only while the external source app, source version,
profile digest, and configured provider profile remain available. Otherwise
Chat clears the selection and uses its default. Historical composition receipts
retain the exact selected model-profile snapshot and effective capability list.

Chat's prompt layers are transparent but not expansive: runtime identity is on
by default, while app inventory and connector/profile identifiers are off by
default. The host does not include secrets, base URLs, file paths, tool outputs,
or conversation history in the system prompt. There is no `llm.alter_system_prompt`
grant; prompt composition is host-owned configuration, not a capability.

Reading-opportunity observation is opt-in telemetry with a deliberately narrow
ceiling. Chat observes nothing until an installed extension asks. What crosses the
sandbox boundary is bounded aggregates — cumulative qualified-visible
milliseconds and a 32-band exposure bitset per session. Raw geometry is converted
at the host boundary and discarded, so no scroll offset, viewport size,
intersection ratio, focus-event log, pointer path, keystroke, window title, or
DOM content outside the owning response is ever persisted or sent. Observation
requires no grant because it produces no cross-app or external authority: an app
receives aggregates about its own extension's response and nothing else.

The resulting estimate is an upper bound on what was *possible*, not a
measurement of what happened. It is never authority: it cannot mark text read,
cannot override or weaken an explicit mark, and is not an input to any grant,
approval, or audit decision. Kestral does not detect attention, comprehension,
actual reading, or reading speed, and the estimate must not be presented as if it
did. Concurrent windows are capped by elapsed wall time so aggregates stay
physically possible, preserving uncertainty rather than inventing an allocation.
Crash or forced shutdown may lose the unflushed interval; this is not
crash-complete telemetry.

Model-facing extension state has no direct path into a request. Only text
accepted through `chat.inject_user_context` is actionable, and its authority is
revalidated as described above. What a mark or derived estimate means remains
app-owned guidance; an enabled app skill can explain it but cannot grant the
injection capability.

Sandboxed surfaces may persist bounded JSON in a host-owned namespace scoped by
their live app and surface binding. This private state path has no cross-app or
external authority and is therefore not a capability or grant use. It cannot
name another app, read files, or access secrets. Cross-app reads of the same
state remain ordinary grant-mediated capabilities. Native backend code for the
owning app can read its app data directory, so the store does not isolate a
surface from its own backend.

Backend-free apps may separately declare bounded host-managed domain data. The
owning live surface can use only its own declared record and document
collections through the closed `window.appHost.data.v1` or `data.v2` bridge; it
cannot supply an app identity or path. This private owning-app access is not
delegated authority and creates no grant or Run. Generated cross-app reads are
ordinary capabilities: they require
a grant, an exact `app-data:<provider>:<collection>` invocation resource, and a
Run through the full action path. Chat and agent dispatch derive that resource
from the exact export schema's `x-kestral-managed-data-export` collection
annotation, which package inspection checks against the declared export.
This metadata confers no grant. Contract v2 proposal capabilities are also
ordinary grants and Runs. They require an exact collection, record, or document
resource scope derived from the host-generated schema, even when a standing
grant says all resources. The handler revalidates package/contract bytes and
the current target generation or revision before returning an artifact draft;
it cannot mutate managed data. The kernel validates and stamps that artifact in
the normal finalization transaction. A proposal artifact is reviewable data,
not an authorization decision. Applying it is a frontend-owned CAS operation.
Contract v1 and v2 deliberately have no delegated managed-data writes because
current handlers cannot defer a data commit until finalization.
Host-managed persistence removes the owning app's need for native code but is
not OS isolation from some other unsandboxed process running as the same account.

The host uses bounded process handling, strips ambient credentials from worker
protocols, verifies packaged payloads, and surfaces the authority mode. Those
controls contain failures and reduce accidental authority; they are not the
[backend sandbox](#backend-sandbox).

Host-owned JSON files are owner-only on Unix. This prevents other local OS
accounts from reading profile metadata through permissive default umasks, but
does not protect stores from native backend code running as the Kestral account.
Atomic replacement, checksums where present, and strict document validation are
crash/corruption controls, not authentication against a process with that same
account's filesystem authority.

## Design success criteria

The behavioral suites enforce the central claims:

1. Chat uses the public app API and remains ordinary userland.
2. The primitive count remains five.
3. A third-party app with the same grants receives the same capability access.
4. Every artifact can be traced through provenance to a Run, capability, grant,
   producer, and initiator.
5. A bare MCP tool becomes useful through generic forms, result artifacts, and
   approval-required grants without entering the kernel ontology.
