---
title: Hindsight Memory example
layout: default
parent: Extending Kestral
nav_order: 4
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Hindsight Memory example
{: .no_toc }

1. TOC
{:toc}

**Hindsight Memory** (`com.ma-zierl.hindsight-memory`) is an in-tree authoring
example under `examples/hindsight-memory`. It gives Kestral durable,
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

Kestral does not start, stop, or update the Hindsight server. Hindsight's own
API key authentication is not supported yet because packaged MCP backends
cannot receive broker-managed secrets. Bind the server to loopback or a network
you trust instead of putting a key in plain configuration.

## Install and set up

1. Install Node.js 22 or newer on the machine that runs the Kestral host.
2. In a Kestral source checkout, build the package:
   `cd examples/hindsight-memory && npm run build`.
3. Open **Apps → Install an app** and select the `examples/hindsight-memory/dist`
   directory. Review the requested permissions:
   - The app's own dashboard actions. Destructive actions (forget, retention,
     namespace deletion) and corrections require approval each time.
   - **Chat** reading the conversation you are viewing, and adding recalled
     memories as context. These cover all conversations, so Kestral marks them
     as broad and leaves them unchecked by default. Deny them to keep automatic
     memory off completely.
   - Letting Chat use the **recall** and **reflect** tools, which notify you,
     and the **remember** tool, which needs your approval each time.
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
- **Importing** and **automatic capture** send content to your Hindsight server
  under the `silent` permissions you approve at install. There is no per-batch
  or per-message Kestral prompt. Their consent is the app's own: the server
  confirmation above, the import preview checkbox, and the automatic-memory
  switches. Revoke either permission in **Settings → Permissions** to stop them
  entirely.

## Namespaces and identities

A namespace is a named memory space, such as *Personal* or *Work*, mapped to its
own Hindsight bank. Hindsight never mixes banks during recall. As a second
guard, every stored item is stamped and tagged with its namespace. Recall keeps
a result only with positive evidence that it belongs to the namespace: its
stamp, its tag, or a source recorded in that namespace's ledger. It drops and
counts every other result.

- One namespace is the default. Chat conversations use it unless you bind a
  conversation to another namespace with **Change namespace** in that
  conversation's Memory strip.
- A namespace that is not **available to Chat** can still be imported into and
  inspected from the dashboard, but Chat's tools and automatic recall refuse
  it.
- The Chat tools take the conversation from Kestral's host-injected thread
  binding, not from the model. A model therefore cannot pick a different
  namespace.
- Bank processing overrides are passed to Hindsight's per-bank configuration,
  for example `{"retain_extraction_mode": "concise"}`. Server-wide model and
  embedding choices stay on the server.

These namespaces are enforced by the app, not by the kernel. Kestral's
[named identities]({{ internal_link_prefix }}{% link permissions-and-files.md %}#named-identities)
are separate `identity.<uuid>` principals with their own grants, but Hindsight
namespaces are not mapped to them; see [Limitations](#limitations).

## Automatic memory in Chat

Automatic memory is off by default. It has two switches, under the dashboard's
**Automatic memory in Chat** heading or in **Settings → App settings**:

- **Capture Chat conversations** stores the conversation you are viewing after
  each update. Only completed user and assistant messages are captured. The
  conversation is stored as one Hindsight document and replaced when it grows.
  A long conversation is stored from its newest 500 messages, each cut to
  20,000 characters, and a transcript over 600,000 characters keeps its newest
  part.
- **Add recalled memories to Chat** recalls memories related to the latest
  exchange and adds them, with their sources, as context for your *next*
  message. Recall does not see a draft you have not sent yet. Ask Chat to use
  the recall tool when you want memory for the message you are writing.

Both switches work through a small **Memory** strip that the app contributes to
each Chat conversation. The strip runs only while that conversation is open.
**Turn memory off for this chat** is a temporary-chat switch: that conversation
is not read, captured, or given recalled context, and Chat's memory tools refuse
it. Earlier captures stay until you forget them in the dashboard.

Turning memory off for a conversation, or choosing another namespace for it,
withdraws recalled context that the strip added earlier at once. After you turn
off **Add recalled memories to Chat** or make the namespace unavailable to
Chat, the strip withdraws it the next time it runs in that conversation.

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

## Inspect, correct, and forget

The dashboard lists memories and sources per namespace. Every memory shows how
it was derived:

- **extracted from conversation**: a fact Hindsight extracted from imported or
  captured conversation evidence.
- **stated by you**: a fact from a saved memory, custom instructions, or
  something you asked Chat to remember.
- **inferred across sources**: an observation Hindsight consolidated from
  several memories.

The source line shows the origin, the provider, the conversation title, and the
source date. Sources also show their source ID, import, and message and
attachment counts.

| Action | Effect |
|---|---|
| **Correct** | Replaces the memory text in Hindsight. |
| **Forget** | Retires one memory so it is no longer recalled. Hindsight keeps an archived audit copy; forget its source to erase it. |
| **Forget source** | Deletes the source document and every memory Hindsight extracted from it, and removes it from the app's ledger. |
| **Reindex** | Asks Hindsight to re-extract memories from a source with its current processing settings. |
| **Apply retention now** | Deletes sources stored longer ago than the namespace's retention period. Retention counts from when Kestral stored a source, not from the original conversation date. |
| **Delete namespace** | Removes a non-default namespace and, if you choose, its whole Hindsight bank. |

Retention is applied when you choose **Apply retention now**. Kestral has no
scheduler, so the dashboard shows how many sources are past retention.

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

- Namespace isolation is enforced by the app and by separate Hindsight banks.
  Named identities have independent kernel grants and `DelegatedRun`
  attribution, but Hindsight does not bind namespaces to them. A grant to the
  app or to its Chat tools therefore covers all namespaces that are available
  to Chat, whichever identity holds it.
- Hindsight API-key authentication is not supported.
- Recalled context reflects the conversation up to its last completed message.
- The Memory strip remembers each conversation's switch and sync progress in
  Kestral's per-app surface state, which holds at most 2,000 entries. After
  about 2,000 conversations, the strip reports that limit for new conversations
  instead of syncing them; the backend's own off switch still applies.
- Retention runs only on request.
- Attachment contents are not imported.
- The source ledger is one JSON file, which suits thousands of sources but not
  millions.
- The app is an authoring example qualified by core CI. It is not an
  independently released or curated app.
