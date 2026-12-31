---
title: Hindsight Memory
layout: default
parent: Extending Kestral
nav_order: 4
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Hindsight Memory
{: .no_toc }

1. TOC
{:toc}

**Hindsight Memory** (`com.ma-zierl.hindsight-memory`) is an optional
app in `apps/hindsight-memory`. It gives Kestral durable,
provider-independent memory backed by a self-hosted
[Hindsight](https://github.com/hindsightai/hindsight) server. It imports
ChatGPT, Claude, and Gemini history, can capture Kestral chats, and recalls
relevant context in any conversation regardless of which model provider that
conversation uses.

Like every Kestral app it is ordinary userland. It adds no kernel primitive and
no host special case. Memory lives in Hindsight banks and in the app's own data
directory, and every action it takes on your behalf through Kestral is a Run
under a grant. Core CI builds and tests it, but Kestral never bundles or
auto-installs it.

{: .warning }
The backend is an unsandboxed Node.js process (`backend.kind = "mcp-stdio"`).
It runs with your operating-system account's authority, including direct
network access to the Hindsight server you configure. Release builds activate
it only after the host-wide unsafe-backend opt-in described in
[Alpha limitations]({{ internal_link_prefix }}{% link honest-gaps.md %}).

## Deploy Hindsight

Hindsight Memory talks to a Hindsight HTTP API (tested against API 1.3). Run
the server yourself, for example with Docker:

```bash
docker run -it --name hindsight --restart unless-stopped \
  -p 8888:8888 -p 9999:9999 \
  -e HINDSIGHT_API_LLM_PROVIDER=ollama \
  -v hindsight-data:/home/hindsight/.pg0 \
  images.hindsight.ai/hindsight:latest
```

Hindsight extracts facts with a language model and indexes them with an
embedding model. **Those models are configured on the Hindsight server, not in
Kestral.** Choose a local provider (`ollama`, `lmstudio`, or `llamacpp`) if no
content may leave machines you control. A hosted provider such as `openai` or
`anthropic` receives every imported or captured conversation that Hindsight
processes. See Hindsight's model documentation for the full list of providers
and settings.

Kestral does not start, stop, or update the Hindsight server. Without an API key,
anyone who can reach the server can read your memories, so bind it to loopback or
a network you trust. To require a key, start Hindsight with its built-in
extension, for example with these additional Docker options:

```bash
  -e HINDSIGHT_API_TENANT_EXTENSION=hindsight_api.extensions.builtin.tenant:ApiKeyTenantExtension \
  -e HINDSIGHT_API_TENANT_API_KEY=your-secret-key \
```

Then save the same key in Kestral under **Settings → Apps → Hindsight Memory →
hindsight-server credentials**. Kestral keeps it in your operating system's
credential vault and gives it to the app only with each call. The app sends it
only to the server address you confirmed, only over `https://` or to a server on
the same computer, and never after a redirect. If you change the server address
and confirm the new one, the saved key goes there, so clear or replace it first
when the new server is not meant to have it.

## Install and set up

1. Install Node.js 22 or newer on the machine that runs the Kestral host.
2. Open **Apps → Install an app → Public Git URL** and enter
   `https://github.com/ManuelZierl/kestral/tree/main/apps/hindsight-memory`.
3. Choose **Review app** and check the requested permissions:
   - The app's own dashboard actions. Destructive actions (forget, retention,
     namespace deletion) and corrections require approval each time.
   - **Chat** reading the conversation you are viewing. This covers all
     conversations, so Kestral marks it as broad and leaves it unchecked by
     default. Automatic capture needs it.
   - Letting Chat use `memory.recall` (before it answers), `memory.query`
     (when the model asks) and `memory.summarize` (Hindsight reflect) on the
     `memory-ns:personal` resource only. Without `memory.recall`, automatic
     recall stays off. Every other namespace, identity, and tool needs its own
     permission; see [Memory tools](#memory-tools).
4. Open **Hindsight Memory** from the sidebar and choose **Load status**.
5. Under **Server and consent**, enter the server address. Say whether the
   server sends content to local or external models, describe its setup, tick
   the confirmation, and choose **Save server settings**.

Until you confirm, the app sends nothing except health and version checks.
Changing the server address withdraws the confirmation, and editing the address
in the dashboard clears the confirmation box, so you confirm again for the new
server. The address cannot contain a user name, password, query, or fragment.
The app refuses HTTP redirects, so content goes only to the address you
confirmed.

Kestral confirmations depend on the action:

- Reads and local setting changes ask for a host confirmation each time. This
  is Kestral's alpha guard for custom app surfaces, not an app setting.
- Corrections, reindexing, namespace changes, and destructive actions go
  through Kestral's trusted approval prompt each time.
- **Importing**, **automatic capture** and **automatic recall** send content to your Hindsight server
  under the `silent` permissions you approve at install. There is no per-batch
  or per-message Kestral prompt. Their consent is the app's own: the server
  confirmation above, the import preview checkbox, and the automatic-memory
  switches. Revoke a permission in **Settings → Permissions** to stop them
  entirely.

## Namespaces and identities

A namespace is a named memory space, such as *Personal* or *Work*, mapped to its
own Hindsight bank. Hindsight never mixes banks during recall. As a second
guard, every stored item is stamped and tagged with its namespace. Recall keeps
a result only with positive evidence that it belongs to the namespace: its
stamp, its tag, or a source recorded in that namespace's ledger. It drops and
counts every other result.

- Each namespace belongs to one principal: ordinary **Chat** (`chat`), or one
  of Kestral's
  [named identities]({{ internal_link_prefix }}{% link permissions-and-files.md %}#named-identities)
  (its `identity.<uuid>` ID). Enter the principal under **Belongs to** when you
  create the namespace. A namespace with stored sources cannot move to another
  principal; create a new namespace instead. A new namespace also needs an
  empty bank: the app refuses one that already holds memories, for example from
  a deleted namespace whose bank you kept.
- Each namespace has the Kestral resource ID `memory-ns:<namespace>`, shown in
  the dashboard. The [memory tools](#memory-tools) need a permission for that
  exact resource, so Kestral itself refuses them for every other principal. As
  a second guard, they refuse a call from any principal other than the one the
  namespace belongs to, even when a permission was issued to it by mistake.
  The app's other tools have no such limit; see [Limitations](#limitations).
- One namespace is the default. Automatic memory uses it unless you bind a
  conversation to another namespace with **Change namespace** in that
  conversation's Memory strip. The default belongs to Chat. A conversation can
  use only namespaces of its own principal; see
  [identity conversations](#conversations-with-a-named-identity).
- A namespace that is not **available to Chat** can still be imported into and
  inspected from the dashboard, but the memory tools and automatic recall
  refuse it.
- Bank processing overrides are passed to Hindsight's per-bank configuration,
  for example `{"retain_extraction_mode": "concise"}`. Server-wide model and
  embedding choices stay on the server.

## Memory tools

The app implements Kestral's
[scoped memory contract]({{ internal_link_prefix }}{% link writing-apps.md %}#scoped-memory-v1).
Chat and named identities use these tools under their own permissions:

| Tool | Does | Permission resources |
|---|---|---|
| `memory.recall` | Finds memories for the message you just sent. Called by Chat, never by a model. | `memory-ns:<namespace>` |
| `memory.query` | Recalls memories related to a query, with their sources. | `memory-ns:<namespace>` |
| `memory.summarize` | Asks Hindsight to reason over the namespace and answer, with the memories it used. | `memory-ns:<namespace>` |
| `memory.put` | Remembers the content of one approved artifact. Putting it again replaces the copy. | `memory-ns:<namespace>` and the artifact ID |
| `memory.delete` | Deletes the remembered copy of an artifact and every memory extracted from it. | `memory-ns:<namespace>` |

The model names the namespace, and Kestral offers it only the namespaces its
permissions cover. The tools also receive the current conversation from
Kestral, so they refuse a conversation whose memory is turned off.

To give a named identity its own memory:

1. In the dashboard, create a namespace such as `finance` with **Belongs to**
   set to the identity's `identity.…` ID, which **Settings → Identities**
   shows.
2. In **Settings → Permissions → Add permission**, choose the identity as the
   holder, **Hindsight Memory** as the provider, and `memory.query`. Enter
   `memory-ns:finance` as the resource ID. Repeat for `memory.summarize` if
   you want it.
3. For `memory.put`, enter the namespace resource and the artifact ID,
   separated by a comma, and keep **Ask me every time**. For `memory.delete`,
   enter only the namespace resource.

Chat's install-time permissions cover only `memory-ns:personal`. Add the same
kind of permission with `chat` as the holder for another Chat namespace. A
local-only artifact is refused by `memory.put` while your server confirmation
says content goes to external models.

To add a fact without an artifact, import it as a saved memory under
**Import history**.

## Automatic memory in Chat

Automatic memory is off by default. It has two switches, under the dashboard's
**Automatic memory in Chat** heading or in **Settings → App settings**:

- **Capture Chat conversations** stores the conversation you are viewing after
  each update. Only completed user and assistant messages are captured. The
  conversation is stored as one Hindsight document and replaced when it grows.
  A long conversation is stored from its newest 500 messages, each cut to
  20,000 characters, and a transcript over 600,000 characters keeps its newest
  part.
- **Recall memories before Chat answers** looks up memories for each message
  after you send it and before the model answers, from the first message of a
  new chat on. The model gets them with that one message only, whichever
  provider it runs on. The next message starts a new lookup, so a new topic gets
  its own memories. A short message is also looked up together with the exchange
  before it, because "and when?" says little alone.

Below your message, Chat shows which memories were used and where each comes
from. When something is wrong with one, correct or forget it in the dashboard;
the copy shown with an earlier message stays in that chat. Recall never blocks
a reply for longer than 10 seconds. If the server is slow, unreachable or not
permitted, Chat answers without memory and says so with the message.

Automatic capture works through a small **Memory** strip that the app contributes
to each Chat conversation, and only while that conversation is open. The strip
also has **Turn memory off for this chat**, a temporary-chat switch: that
conversation is not read or captured, nothing is recalled for it, and the memory
tools refuse it. Nothing from it reaches your Hindsight server. Earlier captures
stay until you forget them in the dashboard.

Version 0.4.0 recalled memories only after a reply, for the next message, and
stored them in the chat. After the update Kestral no longer sends those stored
texts. **Model context** marks them as not sent any more.

### Conversations with a named identity

A conversation bound to a named identity uses only namespaces that belong to
that identity, for both capture and recall:

- With one such namespace, the strip uses it.
- With several, memory pauses until you pick one with **Change namespace**.
- With none, the conversation is skipped: nothing is sent to Hindsight. Create a namespace with **Belongs to** set to the
  identity to start. It never falls back to Chat's memory.

Automatic recall also needs a `memory.recall` permission for the identity and that
namespace. Without one, each message says that the permission is missing.

Version 0.2.0 could not see identities and stored these conversations in Chat's
namespaces. After updating, open the conversation: the strip tells you when an
earlier copy is still stored there. The app does not delete that copy by itself. Remove it with
**Forget source** in the dashboard.

## Import history

Under **Import history**, choose a file, preview it, choose the target
namespace, confirm, and start. The file is parsed inside the dashboard, and
nothing is sent before you confirm.

| Format | File | What is kept |
|---|---|---|
| ChatGPT conversations | `conversations.json` from **Settings → Data controls → Export data** | Conversation ID, title, creation and update times, the visible branch of each conversation with each message's role, time, ID, and parent, and attachment names. Messages on edited or regenerated branches that are not visible are counted but not imported. Hidden system messages are skipped. |
| Claude conversations | `conversations.json` from Claude's data export | Conversation UUID, name, times, messages with sender, time, UUID, parent, and attachment names. |
| Claude projects | `projects.json` from Claude's data export | Each project's description and custom instructions, as an instruction set. |
| Gemini Apps activity | `MyActivity.json` from Google Takeout (**Gemini Apps** activity) | One prompt and its response per activity, with its time. Takeout has no conversation IDs, so the identity is derived from the activity time and prompt text. |
| Saved memories | Plain text, one memory per line | Each line as a memory stated by you, attributed to the provider you choose. ChatGPT's and Claude's saved memories are not part of their data exports, so copy them from the provider's memory settings. |
| Custom instructions | Plain text | The whole text as one instruction set. |

Attachment contents are not imported: only their names are recorded with the
conversation. Unsupported files are refused as a whole. A malformed record in a
supported file is reported in the preview and skipped without losing the valid
records. The formats are validated against synthetic fixtures modelled on the
published export structures. Providers change their exports without notice;
report a file that no longer parses.

Imports are idempotent and resumable:

- Each source maps to a stable Hindsight document ID. Re-importing an unchanged
  item is skipped without contacting the server. A changed item replaces its
  previous document.
- Items are sent in batches of at most 25. If the server becomes unavailable,
  the batch stops, the failures are listed, and the progress already made is
  kept. To resume, choose the same file again and start the import again.
- Hindsight extracts memories in the background, so recall improves as that
  processing completes.

### Move from ChatGPT or Claude

An import gives Kestral's chats *memories* of your old conversations. It does
not bring the conversations back as chats you can open and continue.

1. Request the export: in ChatGPT under **Settings → Data controls → Export
   data**, in Claude under **Settings → Privacy → Export data**. Unpack the
   archive and keep it. It is your backup, and the import never changes it.
2. Saved memories and custom instructions are not in the conversation file.
   Copy them from the provider's settings into two text files.
3. Check the file on your computer before anything is sent. The command below
   sends nothing and prints only counts, never titles or text. With
   `--rehearse` it also runs the import against a stand-in server in memory,
   interrupts it, continues and repeats it. Run it in a checkout of the
   repository with Node.js 22:

   ```sh
   node apps/hindsight-memory/scripts/check-export.mjs path/to/conversations.json --rehearse
   ```

4. Create a separate namespace for the import, for example `chatgpt-history`.
   You can then delete everything it brought in with **Delete namespace**, which
   is the way back if you do not like the result.
5. Import the conversations, then the two text files as **Saved memories** and
   **Custom instructions**. Compare the numbers with those of step 3.
6. When Hindsight has finished, ask about ten things you remember from the old
   chats, some from long ago and some that changed later. Correct or forget what
   is wrong. Only then delete anything at the old provider.

A synthetic export of 5,000 conversations with 100,000 messages (89 MB) was
read in under a second, sent to the stand-in server in about eight seconds, and
used 1 GB of memory at the peak. A real server takes far longer, because its
model reads every conversation. No real export has been checked yet.

## Inspect, correct, and forget

The dashboard lists memories and sources per namespace. Every memory shows how
it was derived:

- **extracted from conversation**: a fact Hindsight extracted from imported or
  captured conversation evidence.
- **stated by you**: a fact from a saved memory, custom instructions, or
  an artifact you approved for `memory.put`.
- **inferred across sources**: an observation Hindsight consolidated from
  several memories.

The source line shows the origin, the provider, the conversation title, and the
source date. Sources also show their source ID, import, and message and
attachment counts.

| Action | Effect |
|---|---|
| **Correct** | Replaces the memory text in Hindsight. The approval shows the stored text and the correction. |
| **Forget** | Retires one memory so it is no longer recalled. The approval shows its text. Hindsight keeps an archived audit copy; forget its source to erase it. |
| **Forget source** | Deletes the source document and every memory Hindsight extracted from it, and removes it from the app's ledger. |
| **Reindex** | Asks Hindsight to re-extract memories from a source with its current processing settings. |
| **Apply retention now** | Deletes sources stored longer ago than the namespace's retention period. Retention counts from when Kestral stored a source, not from the original conversation date. |
| **Delete namespace** | Removes a non-default namespace and, if you choose, its whole Hindsight bank. |

For **Correct** and **Forget**, the app compares the text in the approval with
the memory stored in Hindsight and changes nothing if they differ. An app or
agent therefore cannot show you one memory and change another. If someone else
changed the memory in the meantime, list the memories again. The other actions
in the table show the ID of the source or namespace.

Retention is applied when you choose **Apply retention now**, and the
dashboard shows how many sources are past retention. To apply it on a
schedule, create a
[routine]({{ internal_link_prefix }}{% link permissions-and-files.md %}#routines)
for the Routines app that calls `apply_retention` from Hindsight Memory with
input `{"namespace": "personal"}` on a UTC cron such as `0 3 * * *`. Grant the
Routines app `apply_retention` in **Settings → Permissions**. With
**Ask me every time**, each run waits in the routine approval inbox on the Routines page. The app
itself has no scheduler, so retention does not run while Kestral is closed.

## Data and recovery

The app keeps one versioned file, `memory-state.json` (data format 1), in its
Kestral app-data directory. It holds settings, namespace definitions,
per-conversation memory switches, the source ledger, and recent import
progress. Memories themselves live only in Hindsight.

Writes replace the file atomically. A write interrupted before completion
leaves the previous file authoritative. A corrupt file, or one written by a
newer package, is refused and left untouched, and every action then reports
the problem. The package declares Kestral's app-data migration command for
format 1. No transition exists yet, and any other version is refused without
changing the staged data. **Purge app data** on uninstall deletes this file but
not your Hindsight banks. Delete namespaces with their banks first if you want
both gone.

## Limitations

- Automatic capture runs under the app's own permission to read every
  conversation, including those of named identities. The
  app itself, not a Kestral permission, keeps each conversation in its own
  principal's namespace.
- Copies of identity conversations that version 0.2.0 stored in Chat's memory
  stay there until you forget them.
- An import or capture counts as stored when Hindsight accepts it. Hindsight
  extracts memories afterwards, and the app does not report a later extraction
  failure, such as an unreachable model. Check the server's log when an accepted
  source produces no memories.
- Only the four `memory.*` tools are limited to one namespace and principal.
  The app's other tools, such as `search`, `list_memories`, `import_items`,
  `forget_source`, and `apply_retention`, serve the owner's dashboard and act
  on any namespace. Granting one of them, or a permission for the whole app, to
  Chat, an identity, or Routines lets that holder use it on every namespace.
- Recall looks at the text of a message, not at attached images.
- The Memory strip remembers each conversation's switch and sync progress in
  Kestral's per-app surface state, which holds at most 2,000 entries. After
  about 2,000 conversations, the strip reports that limit for new conversations
  instead of syncing them; the backend's own off switch still applies.
- Retention runs on request or from a routine, and only while Kestral runs.
- Attachment contents are not imported.
- The source ledger is one JSON file, which suits thousands of sources but not
  millions.
