---
title: Versioning and recovery
layout: default
parent: Operations
nav_order: 2
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Versioning and recovery
{: .no_toc }

1. TOC
{:toc}

Version `0.1.0-alpha.2` is the current public testing release. It opens profiles
written by `0.1.0-alpha.1`, the first public release. All state from development
builds before that is disposable test data and has no compatibility path. Current documents must contain the complete current shape, including
explicit `null` values for nullable persisted fields. Unknown versions, missing
or unknown fields, invalid checksums, and inconsistent identities fail visibly;
Kestral does not guess or silently downgrade development data. The one explicit
pre-publication path migration renames the old single-document
`update-journal.jsonl` to its alpha.1 name, `update-journal.json`, through the
same journaled coordinator used for future migrations.

The host now has the required forward-migration foundation and immutable alpha.1
fixtures. From every public release onward, each later supported Kestral release
must migrate valid released data forward or refuse visibly while preserving the
original. A later release still needs an explicit tested step from each earlier
public format; the coordinator never treats an unknown version as a compatible
empty store. Downgrade compatibility is not promised.

Host-managed data v2 is a host-owned structural migration, not a publisher
migration. When a v2 package opens a valid v1 managed-data store, Kestral reads
the existing record envelope and publishes a v2 envelope only when a v2
mutation commits. Records retain their IDs, revisions, and values. Document
blobs, staged batches, and mutation receipts are new v2-owned state; malformed
or unknown v2 state refuses startup. A published v2 state is not silently read
by a v1 package.

On the first chunk read, Kestral verifies the full document digest and keeps
only 64 KiB block hashes for the most recently read blob in memory. Later
reads check the file length and hash every block containing requested bytes.
Corruption outside that range is detected when those blocks are read or on
full profile validation. No cache files or new persistent formats are needed.

V2 proposal bindings are part of the managed-data contract digest. Changing a
proposal capability, artifact type, target binding, payload schema, or payload
bound therefore participates in the normal managed-data contract compatibility
check and update review. A proposal input carries an exact target generation or
CAS revision; the handler refuses stale or missing targets and creates no data
mutation. The generated artifact envelope is host-derived and its artifact type
schema must match exactly. Existing collection resource IDs remain stable;
record and document targets use the `:record:<uuid>` and `:document:<uuid>`
suffixes. Applying a proposal is a frontend CAS operation, not a migration or a
delegated write.

Persisted-data continuity is distinct from app and API compatibility. Versioned
package, extension, API, surface, and worker contracts may evolve during alpha.
Unknown or incompatible contract versions fail visibly rather than being guessed
or silently reinterpreted. Such evolution does not waive the data promise:
released host-owned state and opaque app-data bytes remain preserved or migrate
forward, while each app publisher owns migration of the records inside its
opaque data.

## App package compatibility

App package format 1 is the public package contract for the complete `0.1`
series. Every later `0.1` host must continue to read every valid format-1
package accepted by an earlier public `0.1` host. Kestral keeps a frozen
format-1 package in the alpha.1 persistence corpus and reads it in the host test
suite as a release gate.

Format 1 may gain an optional field only when omission has an explicit default
and preserves the meaning of every existing package. This is backward
readability: an older host is not required to understand a newer package that
uses the addition. A new required field, changed meaning, removed case, or
other incompatible package change requires a new integer `format_version`;
Kestral does not redefine format 1 or silently translate an unknown format.

## Extension compatibility

Extension contract versions are exact major versions. A contribution mounts
only when its target app is active and declares the same extension-point name
and contract version. Compatible additions preserve the version; a breaking
context, behavior, or contribution change requires a new contract version.
Kestral never guesses compatibility or adapts one version to another.

During alpha, a target may stop declaring an older extension version; Kestral
does not promise that every extension version remains operational throughout
`0.1`. Before an installed target update makes a currently compatible
contribution incompatible, update review names the affected contribution and
the version mismatch. The contribution remains installed with its data intact
and appears as dormant rather than disappearing silently. It becomes mountable
again if an exact target/point/version match is installed later. Publishers
must announce deprecated or removed contract versions in their release notes;
there is no time-based deprecation window in `0.1`.

## Release evidence contracts

`release/promoted-apps.json` format 1 is the core-owned roster for app
compatibility claims. `schemas/external-app-release-evidence.schema.json` format
1 is the app-owned result contract. Both are release metadata, not user data and
not an app package format.

The roster pins the exact Kestral version and tested core commit, external
repository and commit, package version and host-canonical package digest,
extension contributions, and the URL plus SHA-256 of an immutable evidence
document. The evidence binds those facts to one clean external commit, one exact
clean tested core commit, a retained workflow, tested platforms, and all
required lifecycle observations. Unknown
fields, missing checks, non-exact host or extension versions, dirty-source
evidence, unreachable commits, changed evidence bytes, and any result other than
`passed` fail release validation.

Validating this record does not build the app. The app owns its build and tests;
the evidence producer owns the
claim that the recorded package bytes completed the lifecycle run. Kestral's
release workflow verifies the immutable pins and contract consistency rather
than silently substituting another build.

The tested core commit precedes one metadata-only promotion commit because a
commit cannot contain a hash of evidence that names that same not-yet-created
commit. Release validation proves ancestry and permits only
`release/promoted-apps.json` and
`release/v<version>-evidence.md` to differ between those commits. The tested
core commit is an executable/build source freeze. Any code,
dependency, configuration, schema, workflow, or documentation change requires a
new candidate and new external evidence.

## Persisted stores

| Store | Current format |
|---|---|
| Host config storage envelope | v3 (config document v2) |
| Secret reference index | v2 |
| Durable kernel state | SQLite v2; v1 JSON import and portable interchange |
| Installed-app registry | v4 |
| App update journal | v2 |
| App-data active revision and backup index | v1 |
| Profile migration journal | v1 |
| Chat threads | v4 |
| Stored files | One file per SHA-256, no version |
| Trusted notices | v1 |
| Declined permissions (`declined-permissions.json`) | v1 |
| Publisher trust store | v1 |
| File resources | v1 |
| Profile registry, transition, and profile identity | v1 |
| Remote owner passkeys | v1 |
| Pending system reset | v1 |
| Portable workspace archive | v1 |
| Portable import journal | v2 (reads v1) |
| Portable post-import recovery index | v1 |
| MCP gateway audit event | v1 JSONL record |
| Remembered tool server access (`mcp-remembered-access.json`) | v1, new after alpha.1; not part of portable archives |
| Browser custom color profiles | v2 |
| Browser sidebar layout | v2 |
| Browser pending-send recovery | v2 |
| Browser opt-in unsent text | v1, tab session only |
| Named identities (`identities.json`) | v1 |
| Routine definitions, budgets and history (`routines-v1.json`) | v1 |
| Model usage and budgets (`usage-v1.sqlite3`; `usage-v1.json` in portable archives) | v1, new after alpha.1 |
| Private surface state | v2 |
| Host-managed app data | v1 records; v2 records, receipts, staged batches, and content-addressed document blobs |
| App package | format 1 |
| Surface bridge | protocol 3 |
| Provider worker | protocol 2 |
| Agent worker | protocols 1 and 2 |

## Migration ownership

One owner parses and evolves each durable representation:

| Durable state | Migration owner | Location |
|---|---|---|
| Profile registry, transition, and profile identity | `profiles` | Default root and profile root |
| Host config | `config` | Profile root |
| Secret-reference index and derived vault account identities | `config` | Profile root and OS credential vault |
| Checksummed kernel projection | `kernel_state` with the kernel durable types | Profile root |
| Chat threads and pending backend send markers | `chat_store` | Profile root |
| Stored files, such as images in Chat messages (`stored-files/`) | `stored_files` | Profile root |
| Refused, revoked and replaced permissions; absent means none, and portable archives leave it behind | `startup_grants` | Profile root |
| Named identities and routine state | `identities`, `routines` | Profile root |
| Model usage and budgets | `usage` | Profile root |
| Installed-app registry, revision records, payloads, and update journal | `app_manager` | Profile root |
| App-data active revision and backup index | `app_data` | Profile root |
| Opaque records inside an app-data revision | Its app publisher; host copies bytes only | Profile root |
| Host-managed app records and documents | `managed_data` validates the envelope, receipts, blobs, and package schema; the app owns domain meaning | Profile root |
| Private surface-state envelope | `surface_state`; record values remain app-owned | Profile root |
| Trusted notices | `chrome::notices` | Profile root |
| Publisher trust | `publisher_trust` | Profile root |
| File-resource registrations | `file_resources` | Profile root |
| Remote-owner passkeys | `remote_auth` | Profile root |
| Pending system reset | `system_reset` | Profile root |
| Portable archive, staged import, and recovery index | `portable` | User-selected archive path, default root, and profile root |
| MCP gateway audit | `mcp_gateway` | Profile root |
| Remembered tool server access | `mcp::remembered_access` | Profile root |
| Custom themes and preference | Frontend Appearance store | Device-local browser storage |
| Sidebar order, visibility, and collapsed state | Frontend Sidebar store | Device-local browser storage |
| Pending-send retry IDs and active-thread selection | Frontend Chat store | Device-local browser storage |
| Opt-in unsent text | Frontend tab drafts | Browser session storage |

Vault secret values are not copied into a profile candidate or backup. The
coordinator validates the strict owner/name reference index and preserves its
derived profile namespace; the OS credential backend remains the value owner.
Missing values stay missing and are never synthesized. Browser stores are
outside the profile filesystem transaction. Their frontend owners parse exact
versions; pending-send v1 is `{ version: 1, sends: {...} }` and malformed data
is refused rather than converted to an empty retry map.

## Ephemeral state

Runtime authority is not a migration input. Restart recreates invocation and
app workers; disconnects MCP sessions until an explicit reconnect; denies or
abandons transient approvals, pairing/OAuth/WebAuthn ceremonies, and live owner
sessions; rebuilds declared surfaces; discards leases and event inboxes; and
interrupts transient progress and live streams. Kernel recovery closes active
durable Runs other than parked approvals once as `interrupted`, but does not restore the process, handler,
approval, lease, stream, or session that had been executing them.

The kernel snapshot's optional `pending_approvals` list defaults to empty.
An explicitly parked request retains its validated input, exact scope, grant,
provider seal, prompt and UTC deadline. Recovery rechecks consistency before
opening the profile. Dispatch requires a rebound handler and revalidates the
grant and deadline. This is a pending decision, never saved consent.
A parked child Run stays active while its parent Runs end as `interrupted`.
Approving it dispatches the stored request once; the parent never resumes.
An interrupted routine is paused rather than replaying uncertain effects.

Kernel state v1 gained the ledger event `approval-expired`, the Run terminal
state `refused` and the refusal reason `approval-expired`. The change is
additive: state written by earlier releases loads unchanged, and their expired
requests keep the recorded `invocation-cancelled` outcome. A host that predates
these values refuses a profile that contains them and leaves it untouched.

Identity and routine files default to empty when absent. Existing threads
without `identity_id` remain unbound; missing folder `watch_enabled` is false.
A stored event trigger without `change_kinds` accepts every change kind.
A routine's notification choice (`notify`) and its last notices (`notices`) are
optional and left out while unused. Kestral 0.1.0-alpha.1 refuses to open a
routines file that contains them and leaves it untouched.
Unscoped model grants are not converted to wider authority. They stay stored
but no longer authorize a model profile: Chat asks for its exact profile on the
next interactive send, and an installed app holding only an unscoped
`llm-provider` grant receives a visible `no-grant` refusal until the owner adds
a profile or zone permission or installs an update that requests one.

App package format 1 defines an optional `icon` as either an
integrity-covered package image path or a validated name from Kestral's built-in
icon catalog. Packages that omit it use the display name's first letter. It also
defines optional bounded `theme_colors` metadata. These host-only,
app-namespaced presentation defaults do not enter the kernel.

App package format 1 and durable kernel state v1 recognize the grant data scope
`{ "kind": "all-resources" }`. A host that does not know an enum variant must
reject the document rather than narrow or discard authority.

Trusted-notice v1 `grant-use` records require the selected grant ID so the shell
can open the exact permission. Every record also requires an explicit nullable
`acknowledged_at` field. Missing fields invalidate the store.

The host-config storage envelope is v3 and contains a complete config document
whose internal domain version is v2. Its app, connector, MCP, transition,
gateway, and cloud-egress collections are required. Provider profiles require
`default_variant` and `default_text_verbosity`; `null` means to use the
provider's default for that independent control. Streamable HTTP MCP entries
require an explicit authentication shape: `none`, static-header metadata, or, new
after alpha.1, `oauth` with a required nullable `client_id`. Kestral
0.1.0-alpha.1 refuses a config that has an `oauth` server and leaves it untouched.
Secret header values, client secrets, and sign-ins remain only in the OS
credential vault and are not part of the document. `host.default_llm_profile` is also required and nullable: `null`
means Chat has no selected model provider. A fresh config uses `null` and an
empty connector map; a string must resolve to a configured profile.

Chat thread v4 is the only supported chat-store format. Every thread, message,
profile receipt, and composition receipt must contain the complete v4 field set;
nullable values are represented explicitly as `null`. Untouched empty threads
remain runtime drafts and are omitted from the document; draft contributions
give an otherwise message-free thread meaningful persisted content. Contributions
are keyed by `source_app_id` plus
`item_id`, deduplicated on that pair, and removed only through host-owned
commands so persistence stays authoritative. A message and an unsent draft may list attachments: SHA-256, name, type, size and
pixel dimensions. The list is left out while it is empty, so v4 files without
images are unchanged; Kestral 0.1.0-alpha.1 refuses to open a chat file that has
one and leaves it untouched. The bytes are in `stored-files/`, one file named by
its SHA-256 and checked against it on every read. A file that no message or
draft refers to is deleted at startup and after a chat or draft image is
deleted. A missing file does not make a chat unreadable: the image is shown as
unavailable, and the model is told that it could not be sent.
An attached document is stored as SHA-256, name, size, the app that keeps its
text with that app's document ID, a short preview and the parts it could not
read. Any other attached file is stored as SHA-256, name and size.
Files that apps created are in `stored-files/artifacts/`, named the same way. The
artifact holds name, type, size and SHA-256. A file that no artifact and no active
Run refers to is deleted at startup and after a purge.
An imported thread stores its source, source ID, file name, import ID and what was
left out, and each of its messages the source ID and the names of files that stayed
behind. Both are left out for all other threads, with the same effect on older
versions as an attachment list.
A thread may store how it handles older messages, its pinned messages, the summary
with its last covered message, model, Run and time, and why the last summary
failed. A composition receipt may state which earlier messages went along. Both
are left out while there is nothing to say, with the same effect on older versions.
A composition receipt may also list what memory and document apps contributed to
the message; the list is left out while it is empty, with the same effect on
older versions.
A composition receipt records the
system-prompt digest, profile, reviewed skill digests, context and attachment
references, available capability refs, provider profile, selected agent engine,
agent-engine features, and creation time. Chat also retains its exact prompt and
layers for the trusted prompt-transparency UI. Thread v4 also stores bounded,
revisioned app-context entries with their source app version/content hash, source
Run, content digest, exact text, and timestamps. These records are not authority:
Chat revalidates the original Run and grant before each use.
Bounded removal tombstones retain the latest removed revision so an out-of-order
older upsert cannot recreate deleted context. Loading v4 rechecks context
identity uniqueness, timestamps, content digests, and every size/count bound;
malformed state fails fast rather than reaching prompt composition.

Composition receipt v3 requires `injected_context`. It is `null` when no
grant-authorized app context was sent. Otherwise it records the effective
message digest and each entry's installed app identity, revision, source Run,
original grant, and content digest. `exact_message` contains the host-final
message only when exact app-context recording was enabled for that send; it is
explicitly `null` otherwise.

The required nullable `model_profile_ref`, `model_profile_receipt`, and
composition-receipt `model_profile` fields are `null` when Chat uses its default.
A selected receipt pins the external source app/version, profile digest,
connector and model, generation parameters, and configured tool references. A
model profile must also contain `prompt`: `null` preserves the complete Chat
composition, while an object selects Chat layer IDs and custom text. The
composition receipt separately records the exact effective prompt and capability
intersection for the sent turn.

Artifact snapshot reads are not persisted as a separate store in 0.1. Their
runtime limits are fixed in code: exact artifact resource IDs, bounded cursor
pages, and bounded serialized content. Oversized snapshots fail closed rather
than truncating.

Selected chat profiles are host-owned state: the frontend can request a change,
but the host validates the live installed manifest and reviewed skill digests,
stores the exact profile receipt on the thread, and falls back to Standard for
future sends if the selected profile or reviewed skill content is no longer
available. Historical receipts remain pinned to the reviewed source that was
accepted at send time.

Private worker protocols are not persisted and ship with their corresponding
host/app versions. Provider and agent protocol changes require coordinated
host/worker releases. A mismatch is a packaging error and fails the invocation.

Custom color profile v2 is device-local browser storage with a strict
`{ version: 2, profiles: [...] }` document. Every profile has a unique ID and
name, an immutable Light or Dark base mode, one valid value for every
`ThemeColors` token, and an `appColors` map keyed by app ID and app-local token
name. Any other version, missing or extra host tokens, invalid colors, and
duplicate identities are reported in Appearance instead of being applied.
The separate theme preference defaults to System and falls back to System when
its selected custom profile no longer exists.

Sidebar layout v2 is device-local browser storage with the strict shape
`{ version: 2, collapsed, order, hidden }`. Order and visibility refer only to
stable `host:<screen>` and `app:<app-id>` destination IDs; labels and icons are
always resolved from the current host and app manifests. Unknown saved app IDs
do not create navigation entries, and newly available destinations append after
the saved order. Invalid versions, fields, IDs, and duplicate entries are
reported in the sidebar editor instead of being applied. Version 1 migrates
forward by adding the potential generated Kestral documentation MCP destination
to `hidden`; all existing collapse, order, and other visibility choices remain
unchanged. Version 2 then preserves an explicit choice to show that destination
after its server is connected.

Pending-send recovery v2 is device-local. The host address (or desktop) and
authenticated profile ID scope the active thread and retry records. Each
pending send stores a thread ID, request ID and SHA-256 digest of the text,
not the text itself. A manual retry of that message reuses the request ID.
No automatic replay occurs; **Send again** drops the retry record and sends a
new request ID. A request still marked pending when the chat store loads, or
when its chat has no running send, is marked interrupted using the existing
chat store v4 status. The client clears entries for deleted threads
and completed requests it observes. The unscoped v1 keys remain untouched:
their owner cannot be verified. Check the original conversation before
retrying a pre-upgrade send whose result was uncertain.

Opt-in tab drafts use the separate `kestral.tab-drafts.v1` session storage
key with a public identifier of the passkey that signed in and `[scoped thread
key, text]` pairs. The scope includes the host and active profile. The host
derives the identifier with a one-way hash, so it is the same at every sign-in
with that passkey and reveals no credential ID. A session that ends without
**Sign out** leaves the entry for that passkey; a login with another one
discards it, and so does **Sign out**. An entry from an earlier build names one
login instead and is discarded by the next one. This ID cannot authenticate a
request. No draft text is
included in pending-send recovery or portable workspace archives.

Each MCP gateway audit line is a strict v1 envelope with `format_version`, an
RFC 3339 `at` timestamp, and an `event` object whose required `event` name and
event-specific fields describe the security-relevant action. Unknown envelope
fields, malformed lines, timestamps, and missing event names fail profile
validation.

Appearance import/export uses a separate portable format-1 JSON document. It
contains `format`, `version`, `name`, `base_theme`, `colors`, and `app_colors`,
but no local profile ID. Import validates the complete shape and creates a fresh
ID. Surface bridge protocol 3 carries the resolved Light/Dark mode, bounded host
and app CSS variables, and bounded host-authored `hostContext` on init. Only the
exact current protocol version is accepted.

## Crash behavior

Host-owned JSON stores use atomic write, flush, and rename. Kernel state
retains the historical `kernel-state-v1.json` path and lifetime lock to
prevent older hosts from treating a migrated profile as empty. After
migration this file is **SQLite**, not editable JSON. SQLite `user_version`
2 stores a metadata projection, sequenced ledger rows and ID-keyed artifact
rows. Each body has a SHA-256 checksum. Counts, row keys and ledger order
are checked on load. Unknown fields, unsupported versions, checksum errors,
duplicate identities, non-contiguous ledger sequences, invalid Runs, and
artifact/provenance disagreement abort startup. Kestral never replaces corrupt
state with an empty profile.

Startup verifies the alpha.1 `format_version: 1` JSON envelope's
`state_sha256` and replays its contents before conversion. It writes a
sibling database, reopens it and compares the complete projection before
atomic replacement. Interruption recovery can commit with that conversion.
Failure before replacement preserves the original. Older hosts cannot
read the migrated database. Portable export reads a consistent transaction
and serializes v1 JSON; importing uses the same forward conversion.

Run status and record positions are indexed in memory and rebuilt from the
validated ledger on startup. Ordinary Run commits append rows, without
copying prior events. SQLite uses a rollback journal and full synchronization;
allow SQLite to recover a journal left by a crash. Never copy a running
profile's database as a backup.

On Unix, the shared host JSON persistence boundary creates files with mode
`0600` and repairs existing files to that mode before reading them. This keeps
configuration, secret-reference metadata, authentication records, lifecycle
journals, and audit data private to the account running Kestral. Native app
backends run as that same account in the 0.1 series, so file modes do not create
an isolation boundary between Kestral and unsandboxed native backend code.

Profile registry v1 stores `selected_next_launch_profile_id` separately from
the running process's immutable runtime profile identity. Profile creation and
deletion use a v1 transition record so startup can remove an uncommitted
created root or finish cleanup after a committed registry deletion.

Each kernel mutation commits the affected service views before
replacing memory. Invocation completion commits produced artifacts and their
ledger events together. A successful rollback leaves the old state and
memory unchanged. A commit or rollback with uncertain outcome is indeterminate: the live kernel
refuses further durable transitions and requires restart rather than retrying
from stale memory. Restart loads whichever checksummed transition is durable.

Ledger invocation and completion events store payload SHA-256 digests, not full
input/result bodies. Every invocation, result, refusal, cancellation, and
approval event includes its requested data-scope field. Missing digest or scope
fields are invalid.

The v1 kernel projection accepts an optional `artifact_retention_days` map
from existing artifact type to 1–36500 whole days. Missing means no rules.
Artifacts without a `purge` marker retain their original content, including
JSON null. A marker with `version: "1"` records UTC `at` and the SHA-256
of serialized JSON content in `content_sha256`. The title must then be
`Purged artifact` and content must be null. The host rejects inconsistent
markers. These additive defaults require no rewrite on read. Older readers
that reject unknown fields cannot open snapshots containing rules or markers.
Owner edits and affected tombstones commit together; startup applies existing
rules after recovery. Migration validation alone does not run cleanup.

Artifact egress classification is alpha-compatible: old artifact records omit
`data_class` and `derived_from`, and deserialize as `local-only` with no source
links. New local-only records omit both default fields when serialized, keeping
the existing checksum projection stable. Only the kernel stamps `standard` and
source links; artifact proposals cannot supply either.

Startup first acquires the global profile-registry lock, resolves the selected
identity, and acquires the selected profile lock. The profile migration
coordinator then runs before reset recovery and before config, Chat, app,
notice, trust, file-resource, remote-auth, surface-state, audit, or kernel stores
open operationally. The same profile lock is retained by the kernel-state store
for the host lifetime.

A migration records `planned`, `candidate-staged`, `candidate-validated`,
`backup-retained`, `commit-started`, and `committed` in a strict v1 journal. It
copies the complete profile candidate, including opaque app bytes, rejects
symlinks and unknown/corrupt versions, validates cross-store profile and payload
identity, checks package and kernel digests, and proves candidate grants are no
broader than the source. It retains the byte-identical original under
`.kestral-profile-backups/<transaction-id>/`. A restart after any persisted
phase either continues from verified bytes or refuses without replacing the
original; it never opens default-empty operational stores as recovery.

The host holds an exclusive profile lock for its lifetime. A kernel commit writes
a unique temporary file, syncs it, atomically replaces the primary, and syncs
the final file; Unix also syncs the parent directory. An interrupted app update
is separately recorded in `update-journal.json` and completes or rolls back on
startup.
Journal recovery begins during host bootstrap only after trusted-chrome event
delivery is ready. Recovery preserves the recorded prepared, deactivated,
activated, rolling-back, rolled-back, and committed phases, while backend
startup and approval waits occur outside durable kernel and app-manager locks.
Every resumed commit revalidates the retained revision identity, lifecycle
generation, and package digest.

Remote owner authentication v1 stores the immutable WebAuthn RP ID, exact
origin, owner UUID, and registered public credentials in
`remote-owner-auth-v1.json`. Authentication sessions and WebAuthn ceremony
state are not persisted; restart revokes sessions and abandons incomplete
ceremonies. `remote-owner-pairing-v1.json` is a transient, single-use digest with
a ten-minute expiry, not a durable credential store.

A system reset is a restart-transactional profile transition. The host first
writes `kestral-system-reset.json` v1 with the active profile identity. Early on
the next startup, after resolving profile selection but before opening that
profile's operational stores, it validates the identity, clears every credential
named by the protected secret index, and removes current-profile state. It
removes the reset request only after deletion completes. A crash, locked
credential service, malformed secret index, or file deletion failure therefore
leaves the request for a visible retry instead of starting from a partially
reset profile. The profile identity, profile registry, other managed profile
roots, and any in-progress profile-registry transition are preserved.

Portable workspace format v1 is a ZIP whose first member is
`kestral-portable.json`. The manifest records the source profile and host
version, capture time, and the relative path, byte size, and SHA-256 digest of
every content member. Import rejects unknown manifest fields or versions,
duplicate, unmanifested, or missing entries, unsafe paths, size or digest
mismatches, and malformed current store documents before registration or
overwrite.

The archive carries profile-owned durable stores, `stored-files/` and `apps/.data`, but not
package payloads, OS-vault values, remote-owner authentication, external file
targets, lock files, temporary or transition trees, or live runtime state.
Secret owner/name references become a re-entry checklist. File resources become
an unmatched re-registration checklist. Third-party app records become
digest-bound dormant recovery records; their imported kernel app registrations
are removed and every grant involving those app IDs is added to the revoked set
without deleting the issued grant fact. This is monotonic narrowing and forces
normal package verification and permission review on reinstall. The imported
default model profile is cleared so an excluded OAuth credential cannot make the
new profile fail startup; connector definitions stay present for
re-authentication.

Fresh import creates a new managed identity under `profiles/<profile-id>/`,
validates its current stores, commits it through the profile creation journal,
and selects it for the next launch. Current-profile overwrite writes a v2 import
journal and validated candidate, then runs before profile migration and before
operational stores open. It retains the original under
`.kestral-profile-backups/<transaction-id>/`; persisted phases make backup,
commit, validation, and cleanup repeatable after interruption.
The journal records the original operational files' digest before deletion.
Profile identity, registry, other managed profiles and coordination files
stay in place. Failure during removal, copying or validation switches the
journal to `restoring`. Startup retries restoration without needing the
candidate. A failed restore or mismatched backup stops startup with the
journal and backup intact. After verified restoration, restart once more to
open the original. A v1 staged request or verified pre-commit backup upgrades
before replacement. An interrupted v1 commit without a verifiable original
stops for manual recovery; completed imports are validated before cleanup.
The portable archive and recovery index remain v1.

A Run without `RunEnded` is durably closed once as `interrupted` before the host
exposes recovered state. Pending invocations, leases, surfaces, event inboxes,
and handler process state are not restored. Bundled and managed handlers rebind
only when their recovered manifest bytes and content hash match, or, for a
bundled app, when the new declaration passes the declaration-only upgrade rules
below.

Migration authority is monotonic. A source exact capability cannot become
provider-wide; fixed resources cannot become `all-resources`; `notify` or
`requires-approval` cannot weaken toward `silent`; expiry cannot move later;
issued grant facts cannot disappear; and revoked grant IDs cannot disappear.
Owner sessions are not represented in the candidate at all.

## Protected secrets

The v2 secret store is a status-only owner/name reference index. Values live in
Windows Credential Manager, macOS Keychain, or Linux Secret Service through one
host storage boundary. Secret values are never persisted in profile JSON. A
headless Linux host does not fall back to plaintext when Secret Service is
unavailable or locked; it reports an error. Windows accepts at most 2,560 bytes
per credential, so a longer value is kept there as several credentials, and the
first one names them. A tool server sign-in is one JSON value; one that a later
version cannot read counts as signed out.

## App code and data

The optional Scoped Memory example owns `memory.sqlite` in its versioned
app-data revision (format 1, SQLite `user_version` 1). The FTS5 index
stores namespace, artifact and Run IDs, writer and extracted content.
No format transitions are declared.

The optional Documents example owns `documents.sqlite` in its versioned
app-data revision (format 1, SQLite `user_version` 1). On open, version 0.2.0
or later adds unread-region and search-setting tables beside the FTS5 chunk index in one
transaction. Version 0.1.0 ignores them, so reverting the app keeps the index
usable. Versions 0.3.0 to 0.5.0 change no table. Any other `user_version` is refused. No package format transitions are
declared.

Managed app updates retain verified code revisions and can revert to a prior
content-addressed payload without downloading it again. App configuration,
secrets, and data are keyed by app ID and survive the host-orchestrated
uninstall/install code transition. Enable, update, downgrade, and revert always
run the complete permission review again. Kestral persists no approved subset,
so a previously denied or revoked request is never silently restored.

Format-1 packages must declare `data.kind` as `none`, `versioned`, or
`host-managed`. Versioned
packages declare a positive publisher-owned format, an integrity-covered
JSON-RPC migration command, and exact supported `{from,to,destructive}` edges.
The host never parses publisher records. It stores the active pointer in
`app-data-state-v1.json` and app bytes in host-indexed
`app-data-revisions/<revision-id>/` directories, separate from the host-owned
surface-state envelope.

An incompatible update stops the old backend, stages a byte copy, checks that
the source stayed unchanged, runs the target package's declared migration, and
starts the target backend against the candidate. The active pointer changes
only after validation. Activation failure restores the source pointer and old
code. The update journal records candidate validation, data commit, and data
rollback phases so every boundary is idempotently recoverable after restart.

The global **Settings → Kestral profiles → App-data backups** count controls
retention, with a minimum and default of one prior revision per app. Old backups
are pruned only after the replacement migration and code transition commit.
During pruning the v1 index has an optional `retired` list of revision IDs
disjoint from the active and retained revisions. The host commits that index
before deleting any directory. If persistence is uncertain, it leaves the
directories alone. Update recovery retries cleanup and clears the list after
deletion. An interrupted older `.pruning-<revision-id>` rename is recoverable
for an indexed backup whose normal directory is absent.
There is no general restore UI yet. A lower code version is refused after an
incompatible data migration unless the active newer package declares the exact
reverse edge and tests it; code-only reversion with an unchanged data format
remains available.

Host-managed contract v1 is a separate backend-free representation. The host
interprets bounded JSON-object records in `managed-data-v1.json`, generates
record IDs, timestamps, revisions, and the store generation, and validates
records against the active package declaration on every open. Atomic mutations
replace the complete document. Equality queries are limited to declared
top-level indexes; indexes may require unique non-null values. Transactions are
limited to the fixed create/replace/delete union. Generated indexed reads may
bind their equality value from trusted current-Chat context rather than model
input. The package declaration supplies lower quotas under host ceilings.

The fixed export input schema includes a host-defined
`x-kestral-managed-data-export` annotation naming its collection. Package
inspection requires an exact match to the export declaration, and Chat/agent
dispatch derives the exact collection scope from it. This does not change the
managed-data file format or widen grants. Pre-publication packages without the
annotation must be rebuilt; they are refused rather than silently activated
with a broken delegated-read path.

The persisted document binds a digest of the contract version, collections,
schemas, indexes, limits, and exports. A package update or downgrade may use a
changed declaration only when all retained records and quotas remain valid.
Before the first mutation under the changed declaration, Kestral atomically
preserves the prior document as `managed-data-contract-backup-v1.json`. An
incompatible declaration refuses activation without changing either file.
Kestral does not infer transformations, run package migration code, silently
drop records, or convert opaque `versioned` data or private surface state into
host-managed data. There is no general restore UI yet.

Bundled apps have a separate declaration-only upgrade path. An installed Chat,
LLM Provider, Artifacts, Permissions, or File Broker declaration may update its
version, display name, or top-level description in place. It may also append
new, uniquely named extension-point declarations to the **end** of its existing
extension-point list, provided every previously offered point retains its exact
name, version, schema, and position. This is additive UI integration, not a new
capability or permission. Removing, reordering, or changing an existing point
still requires a versioned migration.

New capabilities may be appended to the end of the capability list under the
same condition: every existing capability keeps its exact name, description,
effect, schemas, and position. An added capability starts without any grant. A
grant that covered every capability of the provider would silently widen, so the
same atomic step revokes it and issues one grant for each capability it covered,
with the same holder, resources, condition, origin, and expiry. The revoked
grant stays in the history. Surfaces, grant requests, connectors, config,
artifacts, contributions, subscriptions, and all other behavioral declarations
must remain identical.

An existing capability may also gain **optional** input properties, because
every input that was valid stays valid and means the same. The object must have
refused unknown properties before (`additionalProperties: false`), its
`required` list must not change, and nothing else in the schema may differ. This
cannot be used below `not` or `if`. Existing grants on that capability remain.
LLM Provider 0.6.0 uses it to add `images` to the user messages of
`llm.generate`.

File Broker 0.2.0 uses the rule for new capabilities to add `file.read-range`. Profiles written by
0.1.0-alpha.1 keep their file permissions, and reading in parts needs a new one.
An older Kestral that opens such a profile again does not know the added
capability and replaces File Broker, which revokes every file permission.

An added point may activate a previously installed dormant contribution whose
exact contract matches. That contribution was separately reviewed at install
and retains its own grants; no new grant or capability is issued by adding a
point. The atomic transition preserves grants, revocations, Runs, ledger
records, artifacts, and app/config data; the in-place upgrade itself refuses an
incompatible declaration without replacing the installed manifest. In
particular, existing profiles with Chat 0.7.0 (no `message-presentation` or
`thread-principal-actions` point) and Chat 0.7.1 (no `thread-principal-actions`
point) upgrade to Chat 0.7.2 without a destructive reinstall.

At startup every recovered app is dormant until its handlers bind. A dormant
bundled app whose new declaration passes these rules is upgraded in place in
the same atomic step that rebinds it, and, exactly like a plain rebind, any
manifest grant without an active grant behind it is re-requested through
trusted chrome after startup, unless the owner earlier refused, revoked or
replaced it. This matters when another bundled app is replaced in the same
startup: replacing a provider revokes the grants other apps held over it, and
the consumer's upgrade re-requests them instead of leaving them silently absent.
A dormant bundled app whose declaration changed incompatibly is replaced and
re-earns all of its authority through trusted chrome.

The active revision and two newest retained revisions are preserved; older
inactive payloads are pruned. Reversion uses the exact previously verified
bytes and warns when selecting a lower SemVer version.

Uninstall can purge app configuration, credentials, and app data by explicit
choice. Runs and artifacts remain to preserve provenance.

Sandboxed custom-surface state uses `surface-state-v2.json` under each managed
app's data directory. The strict document begins with format `version: 2` and a
host-written `generation`, followed by surface-name and app-chosen key maps with
monotonically increasing revisions and JSON-object values or tombstones. Every
successful write increments the generation in the same atomic document
replacement. This lets a native backend reuse a parsed snapshot only while the
generation from the same opened file snapshot is unchanged. Unknown document
versions or shapes fail visibly; no best-effort downgrade or truncation is
performed.

The record *inside* that envelope is opaque to Kestral and versioned by its
owning app. Its format rules belong to that app's repository and release
documentation. The host preserves valid JSON values and CAS revisions without
interpreting app-owned records.

Chat's `message-actions` extension contract is version 6, documented in
[Writing apps]({{ internal_link_prefix }}{% link writing-apps.md %}). No other contract version is
accepted.

The composition-receipt v3 shape is an embedded substructure of the Chat v4
store, not an independently versioned persisted envelope.

Chat's `message-presentation` extension contract is version 1, documented in
[Writing apps]({{ internal_link_prefix }}{% link writing-apps.md %}). It shares
the `message-actions` v6 context shape but is a separate contract.

Chat's `thread-principal-actions` extension contract is version 1, documented in
[Writing apps]({{ internal_link_prefix }}{% link writing-apps.md %}). It adds the
thread's principal to the `thread-actions` v1 context as a separate contract, so
existing `thread-actions` contributors neither change nor learn it.

Chat's `model-profile-editor` extension contract is version 1. A provider must
declare both the matching contribution and a `model-profiles` config section;
the host does not recognize any external app identity as a special case.
Per-thread receipts include the source app ID. Selection commands use the full
`app-id/profile-id` reference so profiles from multiple contributing apps cannot
collide. Before the app's first schema-validated config write, the absent config
entry represents an empty profile list; saved profile objects and receipts still
require their complete current field set.

System reset is the explicit exception: it removes the current profile's Runs
and artifacts together with all other current-profile state. This destroys
local provenance by design and is guarded by a profile-specific typed phrase.

## Recovery guidance

1. Back up the complete data root while Kestral is closed before recovery tests.
2. Do not edit profile JSON by hand to bypass a validation error.
3. Preserve the reported file before attempting recovery.
4. Restore a full profile backup made while Kestral was closed, or start a clean
   profile and reinstall apps.
5. Restore required credentials separately because directory backups do not
   copy values from the operating system's credential store.

## Schema evolution rules

Before the first publication, persisted and wire formats evolve by replacing
the development shape. Kestral carries one parser per current format or protocol
version and no development-data migrations, aliases, or tolerant readers. Use
this no-compatibility window to simplify formats and remove stale concepts, not
to preserve speculative development shapes.

1. Any shape change updates the format table and strict boundary tests in the
   same change.
2. Host-owned stores continue to use atomic write, flush, and replacement.
3. Unknown fields, missing required fields, and non-current versions fail.
4. Private worker and surface protocol changes require coordinated rebuilds of
   the host and apps.
5. The first public baseline freezes immutable fixtures for every durable store.
6. Later supported Kestral releases migrate valid released data forward before
   operational stores open, or refuse without modifying the source data.
7. Migrations are idempotent, crash-recoverable, and validated across the whole
   profile. They never widen grants, revive revoked authority, extend expiry, or
   persist session-only authority.
8. App-owned data remains opaque to the host. The host stages, indexes, and
   backs up bytes; each publisher owns format versions, fixtures, forward
   migration, destructive-transition disclosure, and any tested reverse edge.
9. Package format 1 follows the `0.1` backward-readability promise above.
   Versioned API, extension, surface, and worker contracts may evolve during
   alpha, but incompatible contracts fail visibly and do not permit released
   data to be discarded or silently reinterpreted.

Update the format table on this page in the same change as any persisted or
wire-format version. Private worker protocols require coordinated host/worker
releases even though they are not persisted.
