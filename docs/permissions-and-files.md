---
title: Permissions and files
layout: default
parent: Using Kestral
nav_order: 4
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Permissions, artifacts, and file resources
{: .no_toc }

1. TOC
{:toc}

## Named identities

An identity is a named assistant with its own model, instructions and
permissions. It is not a Kestral profile, which separates whole workspaces, or
a model profile, which only chooses a model for Chat.

In **Settings → Identities**, choose a name, installed agent engine, model
connector, instructions and skills. The form shows whether the selected
connector is local or cloud. Review the engine and model permissions in
Trusted Chrome. The model connector is pinned. To use another one, create
another identity.

### Use an identity in Chat

Choose the identity under **Identity** in an empty Chat thread. The choice
cannot change after the first message or while a message is running. Start a new
chat to use another identity. Threads without a named identity run as Chat with
Chat's own permissions. Dictation always uses Chat's own transcription
permission.

A thread bound to an identity can use only the tools, files, artifacts and
model granted to that identity. Permissions of Chat and of other identities do
not apply, also for work that the agent engine starts. Chat's **Model profile**
and **Agent engine** choices do not apply either, so Chat hides them there.
The identity's instructions and skills replace Chat's assistant instructions.
Without them, the identity uses the instructions from **Settings → Chat**.

### Local-only and Cloud-enabled

Chat's header names who runs the next message and shows one of these labels.
**Settings → Identities** shows the same label for each identity.

| Label | Meaning |
|:------|:--------|
| **Local-only** | Every active model permission is for a model on this device or your local network. |
| **Cloud-enabled** | At least one active permission allows a cloud model. |
| **No model access** | No model is available with the current permissions and settings. |

Kestral derives the label from the active permissions, not from the identity's
name. It changes when you grant or revoke a permission, or when one expires. For
a thread without a named identity, the label also covers the model that the next
message would ask to use. Chat can be **Cloud-enabled** with a local model
selected, because it still holds permission for a cloud model.

The label covers model requests only. Other apps and tool servers that the
identity may use can still reach the internet, and the label does not isolate a
native worker's operating-system access. See the
[trust model]({{ internal_link_prefix }}{% link trust-model.md %}).

If a connector moves between local and cloud after you created the identity,
Kestral refuses new messages with it. Delete the identity and create a new one.

### Manage an identity's permissions

Open **Permissions** on an identity to see everything granted to it, and who may
ask it. **Manage permissions** opens its section in **Settings → Permissions**,
where you grant files, artifacts and tools to each identity separately.

**Delete identity** revokes its permissions. Its chats stay readable but cannot
continue.

### Ask another identity

For example, give Finance Local access to a statement
artifact and a local model. Only an identity created with a local model can be
asked. To ask from another identity, grant the caller
Finance Local's exact `identity.ask` capability with no resource scope and
**Requires approval**. Supply `question` and `artifact_id`. The target must
have its own `artifacts.read` permission for that ID, and its own approved
`identity.release_summary` permission. Review the proposed summary, recipient
and source in Trusted Chrome. Deny release if it contains private details.
Approval shares that text and stores a standard summary artifact. This flow
does not give the caller a read grant for the source.

## Routines

Open **Routines** and choose **Create routine**. Select the dedicated Routines
app or a named identity. Supply an installed capability's provider, name, JSON
input, and exact resource IDs if needed. The selected holder needs its own
grants. A test is a real invocation and counts toward the budget.

Choose **Interval** in seconds, **UTC cron** (five fields, for example
`0 9 * * 1-5` for weekday mornings), or **Event**. An event **Topic** is a Run
ledger event kind, such as `run-ended`, or `app-data-changed`. Run events from
the routine's own holder never trigger it. For a watched directory, use
`app-data-changed` and filter by the registered folder's resource ID.
Each scan reports new files as `created` and removed files as `deleted`.
Edits, renames and mixed changes in one scan are `updated`. With no
**Change kinds** selected, every change triggers the routine, including a
deletion. Select `created` to react only to new exports. Approve the topic
subscription. The event triggers the configured input; it does not read or
insert file contents. Events are bounded, may coalesce,
and are lost on restart. Missed schedule ticks are not replayed individually.

Set limits for starts per rolling window, simultaneous Runs, child Runs and
consecutive failures. Each limit applies to one routine. The child Run limit
counts every nested and delegated child below one routine Run. Reaching the
start, child Run or failure limit pauses the routine and records a trusted
notice with the reason. Across routines, one holder, the Routines app or a
named identity, has at most eight active routine Runs. Further starts are
skipped, and **Test now** is refused. There is no shared start, child Run or
failure budget per identity. **Pause** cancels active work cooperatively.
**Resume** resets the failure counter, not the rolling charges. Review routine
history and trusted notices before resuming after a budget stop or interrupted
Run.

An action requiring approval waits in the **Routine approval inbox** until
you approve, deny or the deadline passes. **Review later** defers the decision.
The host must be running to trigger work. A running backend-only server can
continue with the desktop closed; quitting the only host stops scheduling.
Nested interactive actions still need a connected owner for live prompts.

## How grants work

A manifest permission request describes a need; it does not grant authority.
The host issues a grant only after a trusted-chrome decision. A grant records:

- the holder app;
- one exact provider capability or all capabilities from one provider;
- no registered resource scope, an exact set of resource IDs, or explicit
  access to all current and future resources governed by the capability;
- an interaction policy: silent, notify, or requires approval;
- a non-expiring or time-limited duration; and
- an audit reason.

Artifact browsing keeps each invocation exact. The bundled artifact browser app
reads only artifact resource IDs authorized for that invocation; it does not
infer neighboring artifacts. Its
`artifacts.query` capability lists only exact-scope metadata plus provenance,
and its `artifacts.read` capability returns exact-id content plus provenance.

Use **Settings → Permissions** to add, change, or revoke grants. Broader
provider-wide scope and silent execution carry more authority than an exact,
approval-required grant. Prefer the narrowest scope that completes the task.
An app manifest may request `all-resources`; this is persistent access to
resources created later as well as resources that exist now. Trusted chrome
marks it as broad and leaves it unchecked by default during install review.

Host-managed collection capabilities use the stable exact resource ID
`app-data:<provider-app-id>:<collection>`. A generated `get` or `list`
capability accepts only that fixed collection and checks that the invocation
scope contains exactly its resource ID. The owning live surface does not need a
grant for direct `window.appHost.data.v1` or `data.v2` access; Chat, agents,
automations, and other apps cannot use that private bridge and must invoke the
exported capability through an approved grant and Run.

Contract-v2 managed-data proposals use additional exact IDs:
`app-data:<provider-app-id>:<collection>:record:<uuid>` and
`app-data:<provider-app-id>:<collection>:document:<uuid>`. The host-generated
proposal schema lets Chat and agents derive these IDs from `targetId`; a broad
all-resources grant never turns into a broad invocation scope. Collection
proposals use the current store generation, while record and document proposals
use the current CAS revision. A successful call creates a provenance-stamped,
reviewable artifact and does not change managed data. The owning surface must
compare and replay that artifact through its own CAS UI; there is no delegated
write path or foreign-artifact read exception.

The bundled **Permissions** app provides three conversational capabilities.
`permissions.list_active` returns the calling app's standing active grants at
snapshot time, including data scopes and interaction conditions. A listed grant
is not necessarily a tool supplied to the model for that turn: a model-profile
allowlist or host contextual rule can narrow the tool set further. The read does
not expose secrets, grant IDs, inactive or revoked history, raw audit records,
requestable permissions, or another app's permissions.

`permissions.list_requestable` returns the bounded, exact catalog of
capabilities declared by installed providers that the calling app does not
currently hold. Each entry includes the provider identity, capability, bounded
capability description, and declared effect so Chat can explain and suggest
available access before asking for it. This is the general permission catalog:
installed app capabilities and connected MCP tools appear under the same model.
An empty list means that no installed capability is currently requestable; it
does not mean the read tool failed. The returned provider metadata is untrusted
descriptive data and confers no authority.

`permissions.propose_grant` can produce a reviewable proposal for the calling
app to use one exact capability from that catalog. When at least one ungranted
capability is eligible, the host supplies this proposal tool with the same exact
choices in its input schema and injects the catalog again when the tool runs.
When none is eligible, the host does not supply the proposal tool even though
Chat's standing grant to the Permissions app remains active. None of these
capabilities can issue, edit, or revoke a grant. The host accepts only a proposal
artifact stamped by the proposal capability, revalidates its fixed shape and
originating app, confirms that the provider and capability remain installed,
and sends the exact request through trusted chrome when the user chooses
**Review and grant**.

Conversational proposals always start as exact, no-resource, non-expiring,
approval-required grants. Resource-bound permissions, provider-wide access,
revocation, and policy or duration changes remain deliberate Settings tasks.
The user may later change the interaction policy in **Settings → Permissions**.
For MCP tools, choosing `notify` or `silent` requires an explicit warning
acknowledgement because future Chat and LLM-driven calls can then proceed
without asking first. Kestral also reports when a broader or less interactive
existing grant already controls the effective policy.

Revocation blocks future calls immediately. In-flight work is revalidated
before finalization, so a late result cannot commit after its authority is
removed.

Chat's `chat.inject_user_context` capability is intentionally powerful. It lets
the holder add bounded text that the model may follow in authorized
conversations. That text can influence Chat to use tools Chat already holds,
although it cannot create a tool or grant. Apps that need this across arbitrary
conversations request `all-resources`; trusted chrome shows the request as broad
and leaves it unchecked by default. Each update is a Run. Chat also revalidates
the update's original grant before every send, so revocation disables stored
text and a replacement grant does not revive it.

Kestral skips `notify` notices for same-provider surface actions. If the policy
requires approval, trusted chrome asks you before each invocation, even for
reads and local writes. Every action still
follows the normal validated Run path and is auditable. Calls from another app,
Chat or an LLM workflow, an agent, automation, or other programmatic code
continue to use the grant's configured silent, notify, or approval-required
policy.

{: .warning }
For a custom app's own reads and local writes you may see two prompts.
The first confirms you want to forward the request. The second approves
the invocation when required by the grant. Effect labels come from the app.

## Let Chat use artifacts

Choosing an Artifacts capability and choosing which artifacts it may use are
separate decisions. **All Artifacts capabilities** means query and read; it does
not by itself authorize any artifact content. Kestral labels that incomplete
state **No artifact access** rather than treating it as broad data access.

Use the Artifacts page instead of entering resource IDs:

1. Open **Artifacts**.
2. Choose **Allow Chat** on one artifact, or **Allow all artifacts** for every
   current and future artifact.
3. Review the grouped `artifacts.query` and `artifacts.read` permissions in
   trusted chrome.
4. Ask Chat to find or read the artifact. New artifact permissions ask before
   each use by default; change that behavior under **Settings → Permissions**
   only when you want less interaction.

The same Chat permissions apply when Chat delegates to the optional Agent
Engine. The engine receives no artifact grant of its own. Before each query,
Kestral resolves the currently authorized artifacts to exact resource IDs. A
broad standing permission can therefore cover future artifacts without putting
an `all-resources` wildcard in the invocation or ledger.

Under **Settings → Permissions**, an Artifacts permission can keep its existing
selected artifacts or explicitly change to **All current and future artifacts**.
The **Add permission** form requires that broad artifact choice; use the
Artifacts page for a narrower selection.

## Share a file or folder

Do not grant an app an arbitrary path. Instead:

1. Open **Settings → File resources**.
2. Choose **Add file** or **Add folder** and select the resource in the trusted
   file picker.
3. Select an installed app.
4. Grant only the operation it needs: list, read, create or replace, or delete.
5. Review the resulting entry under **Settings → Permissions**.

For a registered folder, **Start watching** is an explicit opt-in. Kestral
polls opted-in folders in the host background (whether the desktop surface is
open or not) with a bounded metadata-only scan. New or modified regular files
publish an `app-data-changed` event from File Broker using the exact folder
resource ID; file names, contents, and paths are not included. Watching does
not grant an app any additional read or write access, and it can be stopped
from the same resource card.

The File Broker keeps the canonical path in host-owned settings. Apps receive a
bounded resource view and must call the broker with the resource ID. Different
files and folders can be granted to different apps independently.
One list call accepts at most 1,024 directory entries. Reads and create-or-replace
writes accept at most 1 MiB per call; register a narrower folder or split larger
work instead of sending an unbounded broker request.
The broker syncs a temporary file in the same directory and renames it over
the target in one step. A failed rename leaves the original in place. If
the write succeeds but directory sync fails, check the file before retrying:
the new contents are visible but may not survive a power loss.

Grant access to **Chat** when you want a conversation to use that file or
folder. Chat and the optional Agent Engine pass the selected resource ID through
the normal kernel action path; the Agent Engine does not receive its own file
grant. File operations run with the backend operating-system account and do not
require administrator rights merely because Kestral performs them. A location
that account cannot read or modify stays inaccessible and reports an
operating-system permission error.

Removing a registered resource revokes access tied to it. Historical permission
entries for a removed resource cannot be granted again; register the file or
folder again to create a new resource. Removing access does not delete the
underlying file or folder.

{: .warning }
File-resource grants constrain calls through the File Broker. They cannot
constrain an unsandboxed native backend that reads the filesystem directly.

Audio capture is unrelated to the File Broker. Chat's optional dictation keeps
its bounded clip in memory and sends it only to a granted `speech.transcribe`
provider; it creates no file resource. App surfaces have no microphone access,
and a future external Media app needs its own explicit device and data-access
design.
