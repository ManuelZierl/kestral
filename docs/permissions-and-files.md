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

In **Settings → Identities**, choose a name, installed agent app, model
connector, instructions and skills. The form shows whether the selected
connector is local or cloud. Review the engine and model permissions in
Trusted Chrome. Names are unique and have at most 40 characters.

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

### Manage an identity

Open **Permissions** on an identity to see everything granted to it, and who may
ask it. **Manage permissions** opens its section in **Settings → Permissions**,
where you grant files, artifacts and tools to each identity separately.

**Edit** changes the name, instructions and skills without touching
permissions. Changing the agent app or model removes every permission of the
identity after you confirm, then asks for the two it needs to run; grant files
and tools again. A local identity cannot move to a cloud model, because its
chats would be sent there.

An identity whose permission or agent app is missing says **Cannot run**.
Turning an agent app off lists the identities that use it, and turning it on
again asks for their permissions. **Delete identity** lists its chats, which
stay readable but cannot send, and its routines, which are paused.

### Ask another identity

For example, give Finance Local access to a statement
artifact and a local model. Only an identity created with a local model can be
asked. To ask from another identity, grant the caller
Finance Local's exact `identity.ask` capability with no resource scope and
**Ask me every time**. Supply `question` and `artifact_id`. The target must
have its own `artifacts.read` permission for that ID, and its own approved
`identity.release_summary` permission. Review the proposed summary, recipient
and source in Trusted Chrome. Deny release if it contains private details.
Approval shares that text and stores a standard summary artifact. This flow
does not give the caller a read grant for the source.

## Routines

Open **Routines** and choose **Create routine**. Choose who the routine runs as,
the app and its action, and fill in the inputs. A file or folder is chosen by
name. **Edit inputs as JSON** shows the raw input. The holder needs its own
grant: the form says when it is missing and offers **Grant permission…**, which
asks you in Trusted Chrome for exactly that action and those resources.

Under **Repeat**, choose an interval, **Every day** at your local time, **New
files in a folder**, or, for advanced use, a five-field UTC cron schedule (such
as `0 9 * * 1-5` for weekday mornings) or an event. A daily time is stored in
UTC, so it moves by one hour when your zone changes to or from summer time.

An event **Topic** is a Run ledger event kind, such as `run-ended`, or
`app-data-changed`. Run events from the routine's own holder never trigger it.
Folder events need a watched folder. Each scan reports new files as `created`
and removed files as `deleted`. Edits, renames and mixed changes in one scan are
`updated`. With no **Change kinds** selected, every change triggers the routine,
including a deletion. The event triggers the configured input; it does not read
or insert file contents. Events are bounded, may coalesce, and are lost on
restart. Missed schedule ticks are not replayed individually.

A card shows the schedule, the next run, the last result with **View run** and
links to its artifacts, and the history. History keeps a short excerpt of each
result, at most 400 characters, in the routines file of your Kestral profile.
**Edit** keeps the history and the runs already counted. **Delete** cancels an
open run and removes the routine and its history. **Test now** is a real
invocation and counts toward the limit. Successful runs raise no notice.

Under **Limits**, set runs per period, runs at the same time, tool and model
calls per run, and failures in a row. Each limit applies to one routine. Calls
count every nested and delegated child below one routine Run. Reaching the run,
call or failure limit pauses the routine and records a trusted notice with the
reason; the card says when a run slot is free again. Across routines, one holder
has at most eight active routine Runs. Further starts are skipped, and **Test
now** is refused. **Pause** cancels active work cooperatively. **Resume** resets
the failure counter, not the counted runs.

A run that needs approval does not interrupt you. It appears under **Waiting
for your approval** on the Routines page and in the pending approvals banner,
and waits until you choose **Review…** and answer, or the wait time passes. The
banner and the dialog show how much time is left.
The host must be running to trigger work. A running backend-only server can
continue with the desktop closed; quitting the only host stops scheduling.

### Approvals inside a routine

A routine that runs an agent can reach steps with their own **Ask me every
time** permission, such as a tool call. Those steps wait in the same inbox,
even when no owner is connected. The dialog describes each step like any other
approval, for example the file it would replace, and shows its exact input.
**Allow once** lets that step run once and the agent continues. **Deny** tells
the agent that the step was refused; it can finish without it.

- **Approval expiry** is one deadline for the whole routine Run, counted from its
  start. A step expires up to ten minutes before that, but never earlier than
  half of the remaining time, so the agent can still finish. An answer never
  extends a deadline. The default is five minutes. Set a longer time, and a
  child Run limit above zero, for an agent that works while you are away.
- Waiting for you does not use up the agent's own time limit. It does occupy
  the routine's slot, so further triggers are skipped meanwhile.
- An unanswered request is recorded as **expired** and its action never runs.
  A Run that ends for this reason does not count toward the failure limit. A
  request you deny does count.
- **Pause** withdraws every waiting request of the routine.

If Kestral restarts while a step waits, the request stays in the inbox with the
same input and deadline, but the agent's work is lost. Kestral marks the
routine Run as interrupted and pauses the routine. You can still allow the
waiting step: only that step runs, once, and the agent does not continue. Check
the routine history before you choose **Resume**. A waiting request for a tool
server's tool does not survive a restart, because tool servers disconnect.

### Notifications from routines

Kestral can tell you how a routine went while its window or tab is closed, as
long as the Kestral host is running. An app sends the message. The
[Push Notifications](https://github.com/ManuelZierl/kestral/tree/main/apps/notifications)
app reaches browsers, including those on phones, the [ntfy](https://ntfy.sh) app
and webhooks.

1. Install the app from **Apps** and grant its permissions. They belong to
   **Routine notifications**, a part of Kestral that can use nothing else. They do
   not extend what a routine may do.
2. Open **Routines → Notifications** on the device you want to be notified on.
   Choose **Notify this browser** and allow notifications when the browser asks.
   For ntfy or a webhook, choose **Settings** instead and enter the address.
3. Choose **Send a test**.
4. Edit a routine and choose under **Notify me when it** what you want to hear:
   **finishes**, **fails or pauses**, **needs approval**.

A message says only that a routine finished, did not finish or needs your
approval. **Show the routine's name** adds the name. Inputs and results are never
sent. Selecting the notification opens Kestral at that run. If the run waits for
you, Kestral shows its usual approval dialog there; a notification itself approves
nothing, and someone who is not signed in sees nothing.

**Notifications** on the routine's card shows what became of each message:

- **Accepted** means that the push service, ntfy or the webhook took it. Nobody
  tells Kestral whether the device showed it.
- If a service cannot be reached, Kestral tries again after 30 seconds, then after
  longer pauses. It gives up after a day, or when the approval request expires.
- **Not sent** gives the reason, for example that no browser is registered.

Each routine sends at most 20 notifications an hour. Kestral does not notify you
about a request you denied or a run you cancelled yourself.

**Remove** in the same panel stops notifying a browser. **Sign out** stops this
browser too. If you withdraw the permission in the browser, the app removes that
browser when it next sends something.

#### Requirements for browsers and phones

- Open Kestral at an `https://` address with a certificate the device trusts, or
  at `http://localhost` on the host itself. See
  [Private-LAN access]({{ internal_link_prefix }}{% link lan-access.md %}) for a
  home network or a VPN. Do not open Kestral to the internet for this: the host
  only sends, so the notification itself arrives from anywhere. To open the run
  from outside, the phone needs to reach Kestral, for example through your VPN.
- The Kestral host and the device need internet access to the push service of the
  browser's vendor. The service receives the message encrypted, but sees which
  browser it is for and when.
- On an iPhone or iPad (iOS or iPadOS 16.4 or later), add Kestral to the Home
  Screen first and turn notifications on in the app opened from there. A Safari tab
  cannot receive them.
- On Android, battery saving can delay messages, and force-stopping the browser
  stops them. On a computer, the browser must be running at least in the background.
- The Kestral desktop window cannot receive notifications while it is closed. Open
  Kestral in a browser for that, or use ntfy.

Whoever knows the name of an ntfy topic on a public server can read its messages.
Choose a long random name, or run your own server with an access token.

## How grants work

A manifest permission request describes a need; it does not grant authority.
The host issues a grant only after a trusted-chrome decision. A grant records:

- the holder app;
- one exact provider capability or all capabilities from one provider;
- no registered resource scope, an exact set of resource IDs, or explicit
  access to all current and future resources governed by the capability;
- an interaction policy: **Don't ask**, **Tell me**, or **Ask me every time**
  (`silent`, `notify`, and `requires-approval` in manifests);
- a non-expiring or time-limited duration; and
- an audit reason.

Artifact browsing keeps each invocation exact. The bundled artifact browser app
reads only artifact resource IDs authorized for that invocation; it does not
infer neighboring artifacts. Its
`artifacts.query` capability lists only exact-scope metadata plus provenance,
and its `artifacts.read` capability returns exact-id content plus provenance.

Use **Settings → Permissions** to add, change, or revoke grants. Broader
provider-wide scope and **Don't ask** carry more authority than an exact grant
that asks every time. Prefer the narrowest scope that completes the task.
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
For MCP tools, choosing **Tell me** or **Don't ask** requires an explicit warning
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

Kestral skips **Tell me** notices for same-provider surface actions. Under **Ask
me every time**, trusted chrome asks you before each invocation, even for
reads and local writes. Every action still
follows the normal validated Run path and is auditable. Calls from another app,
Chat or an LLM workflow, an agent, automation, or other programmatic code
continue to use the grant's configured policy.

{: .warning }
For a custom app's own reads and local writes you may see two prompts.
The first confirms you want to forward the request. The second approves
the invocation when required by the grant. Effect labels come from the app.

## Let Chat use artifacts

Choosing an Artifacts capability and choosing which artifacts it may use are
separate decisions. **Artifacts: all current and future actions** covers query
and read, and whatever a later version adds; it does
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

## Find and purge artifacts

**Artifacts** lists the newest first, with the time, 20 to a page. Every model
call leaves a record of its answer; these stay out of the list until you select
**Show model replies**. **Made by** names the producing app, and **View run**
opens the run in **System**.

**Purge content** removes one artifact's title and content after a second
confirmation. Chat cannot read a purged artifact and is told so without asking
you to approve the attempt.

Under **Retention**, choose a type and the number of days to keep it. The page
shows how many artifacts will be purged as soon as you apply it. Later ones are
purged when Kestral starts after they reach that age. A blank number turns
automatic purge off.

## Share a file or folder

Do not grant an app an arbitrary path. Instead:

1. Open **Settings → File resources**.
2. Choose **Add file** or **Add folder** and select the resource in the trusted
   file picker. In the browser against a backend-only server, enter the full
   path on the server under **File or folder path on the Kestral host** and
   choose **Register host path**; `~` is not expanded.
3. Under **App access**, choose the app after **Allow**.
4. Check only what it needs: **List files**, **Read**, **Read in parts**,
   **Create or replace files**, or **Delete files**. A checked box shows current
   access; unchecking it revokes that access. If the same permission covers
   other files or folders, Kestral names them first. The card also lists every
   app that has access, including through a permission for all files, which you
   change under **Settings → Permissions**.
5. Review the resulting entry under **Settings → Permissions**.

A card marked **Missing** points at a file or folder that was moved or deleted.
Chat is told it is missing, and a call for it is refused before you are asked
to approve anything.

For a registered folder, **Watch for file changes** is an explicit opt-in.
Kestral polls opted-in folders in the host background (whether the desktop
surface is open or not) with a bounded metadata-only scan. Added, changed and
deleted regular files publish an `app-data-changed` event from File Broker using
the exact folder resource ID; file names, contents, and paths are not included.
Watching does not grant an app any additional read or write access, and the
same switch turns it off.

An app's own screen can offer the files and folders you granted it as a list.
It sees their names, their kind and the operations you allowed, and nothing about
any other registered file. Without a grant, that list is empty.

The File Broker keeps the canonical path in host-owned settings. Apps receive a
bounded resource view and must call the broker with the resource ID. When Chat
may use a resource, the model receives that ID together with the file or folder
name, so that it can tell resources apart. File errors name the resource and the
relative path, never the location on the host. Different
files and folders can be granted to different apps independently.
One list call accepts at most 1,024 directory entries. A read returns at most
1 MiB, or up to 8 MiB if the app asks for that much; the approval names the file
and says whether the whole file is read. Create-or-replace writes accept at most
1 MiB per call; register a narrower folder or split larger work instead of
sending an unbounded broker request. **Read in parts** lets an
app read a larger file in ranges. The first range returns a file version, and
Kestral refuses every further range once the file has changed, so an app never
joins parts of two versions. **Read** does not include it.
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

Audio capture is unrelated to the File Broker. Chat's optional dictation and voice
conversation keep each bounded clip in memory and send it only to a granted `speech.transcribe`
provider; they create no file resource. App surfaces have no microphone access,
and a future external Media app needs its own explicit device and data-access
design.
