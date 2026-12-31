---
title: Using Kestral
layout: default
nav_order: 3
has_children: true
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Using Kestral
{: .no_toc }

1. TOC
{:toc}

Kestral is a workspace of app-owned experiences, not only a conversation
screen. Chat is installed as the starting app because it offers a low-friction
way to connect a model, ask open-ended questions, and coordinate granted tools.
For repeated, structured, visual, or stateful work, installed apps can provide a
more appropriate document, canvas, form, dashboard, or other focused surface.

## Main screens

| Screen | Purpose |
|---|---|
| **Chat** | Manage threads and talk to the configured model and granted app tools. |
| **Apps** | Inspect, install, update, enable, disable, and uninstall apps. |
| **Artifacts** | Browse durable output produced by app runs, including provenance. |
| **Settings** | Configure models, profiles, tool servers, file resources, package trust, app settings, permissions, appearance, and advanced features. |
| **System** | **Activity**: Run history, newest 25 first with day headings, filters and **Show older**, and trusted notices. **Storage and reset**: local storage paths and the current-profile reset. **About**: host information. |

Installed apps with standalone panel or dashboard surfaces also appear in the
sidebar. A dashboard remains available there when it also integrates with
another app. The fresh profile's saved Kestral documentation server does not
become an app until you explicitly connect it. Its generated MCP app is hidden
in the sidebar by default to keep the workspace navigation focused; after
connection, it remains available in **Customize navigation**. Use the cog button
on an app's **Apps** card to open its settings.
Chat opens **Settings → Chat**, LLM Provider opens **Settings → Model
providers**, and File Broker opens **Settings → File resources**. Other active
apps open **Settings → App settings**. Inactive apps show what must be resolved
first. The host-owned top bar on Chat and standalone app screens has the same
settings shortcut plus a shield button that opens **Settings → Permissions**,
then scrolls to and briefly highlights that app's permission group when it has
permissions to show.

The open page and Settings section are part of the address, so reloading, a
bookmark, and the browser's Back button return to them. Pressing Tab on a
freshly loaded page offers **Skip to content**.

Use **Customize navigation** at the bottom of the sidebar to show or hide any
host screen or installed-app destination and move it up or down. **Settings**
cannot be hidden. The editor is always available, and **Reset to default**
restores the standard order and visibility. Sidebar order, visibility, and
collapsed state are stored only in the current browser or desktop webview; newly
installed apps are appended automatically, except for the default-hidden Kestral
documentation MCP destination. A current-profile system reset also clears this
browser-local layout.

## Work in installed apps

Open an installed app from the sidebar to work in its own surface. The app owns
that task-specific interface; Kestral supplies the sandbox, theme, lifecycle,
validated intents, and permission path. Direct actions in the app remain
attributable capability Runs without an unnecessary second approval prompt.

Apps can also expose capabilities to other granted callers, contribute a
contextual surface to another app, or produce artifacts that retain provenance.
This allows Chat to coordinate work without forcing the complete workflow into
a transcript. Review apps under [Managing apps]({{ internal_link_prefix }}{% link managing-apps.md %}) and
use [Curated apps]({{ internal_link_prefix }}{% link curated-apps.md %}) for independent starting points.

## Appearance

Open **Settings → Appearance** to use the device's System theme, the built-in
Light or Dark theme, or a custom color profile. System follows the operating
system and is the default. Built-in profiles cannot be edited or deleted.

Use the **Create profile** (+) action, name the profile, and start from Light or Dark. Color controls
are grouped by their role; each supports a picker and a precise HEX, `rgb()`, or
`rgba()` value. Saving a new profile selects it immediately. Existing profiles
can be selected, edited, or deleted, and deleting the active profile returns
Kestral to System. Custom profiles are stored only in the current browser or
desktop webview and are removed by a current-profile system reset.

Use a profile's **Export** icon to save a portable JSON copy, or the **Import**
icon to validate, create, and select a profile from a file. An imported name
must not duplicate an existing profile. A profile whose text could not be read
against its background, including in approval dialogs, is not saved or
imported. Installed apps can contribute clearly
named app-specific colors; these appear as additional groups while editing a
custom profile. Apps otherwise use Kestral's existing semantic colors, so one
profile applies to both the shell and sandboxed app surfaces.

## Model providers

Provider profiles live under **Settings → Model providers**. Local and API-key
profiles use **Add another provider**. **Add ChatGPT account** creates a Codex
subscription profile with the ChatGPT backend and a model from the pinned
pi-ai catalog. **Default for Chat** selects the saved profile and configured
model Chat will use, so provider setup and default selection stay on one page.
Give each profile a **Name**; the name is how it appears everywhere and cannot
be changed after the first save. **Base URL** must be a full `http://` or
`https://` address. **Save** also stores an API key typed in the same form;
**Save key** stores or replaces the key alone, which **Discover models** needs
first. If the computer has no usable credential store, the form says so and
does not accept a key.

While creating a profile, select **Use as Chat default** to apply it with
**Save** or **Save & test**. A cloud profile shows one notice naming where chat
content and tool results go: **Accept and make default** applies it, and **Keep
current default** leaves the default unchanged. An accepted profile keeps saying
so; **Withdraw data sharing** takes the acceptance back once another profile, or
none, is the default.
Model requests, model discovery, connection tests, and provider sign-in never
follow HTTP redirects, so enter the provider's final API address; an endpoint
that answers with a redirect fails. Account sign-in and credential refresh use
the provider's own fixed sign-in addresses, and GitHub Copilot requests go to
the API address its account token names, not to the profile's endpoint.

**Google AI (Gemini API key)** uses Gemini API billing, which is separate
from Google AI Pro and Ultra subscriptions. Direct subscription sign-in is
unavailable. The [optional Antigravity agent]({{ internal_link_prefix }}{% link agent-workers.md %}#optional-antigravity-acp-example)
delegates tasks to the official CLI with its own login, model and quota. Its
login and billing source appear under **Settings → Apps**.

Fresh Kestral profiles have no provider profile and no Chat default. Kestral
does not assume Ollama or another local service is running, probe common local
ports, or add profiles without your choice. **No provider selected** clears the
Chat default while keeping saved profiles. When no default is selected, Chat
shows **Configure model provider**; messages receive local setup guidance and
do not start a model-provider worker or network request.

A ChatGPT profile has an explicit **Connected** or **Not connected** account
status. **Connect ChatGPT account** starts host-mediated OpenAI OAuth;
**Reconnect ChatGPT account** replaces an expired or revoked session; and
**Disconnect account** removes the credential from protected host storage.
The UI never receives the access or refresh token. ChatGPT subscription access
requires an eligible Plus or Pro account and consumes provider-managed Codex
quota rather than OpenAI API-key billing.

Use browser login when the Kestral host and browser are on the same desktop.
Use device-code login in split mode, where the provider worker runs on the
backend machine. Built-in OAuth profiles can list their pinned model catalog
before login; the provider still decides which models and quota the connected
account can use.

Use **Discover models** while editing a provider profile to populate the model
picker. When the provider catalog declares thinking variants for the selected
model, Kestral also shows a **Model variant** picker. **Provider default** leaves
the effort unspecified; selecting Minimal, Low, Medium, High, Extra high, or
Maximum saves that effort as the profile default. An app can still request an
explicit reasoning effort for an individual `llm.generate` call, which takes
precedence over the profile default.

When the selected model advertises provider-supported output length control,
Kestral also shows **Text verbosity** with Low, Medium, High, and **Provider
default**. This setting is independent from reasoning effort. Kestral does not
show or send the control for adapters that cannot enforce it. Changing provider
kind clears the old model, reasoning variant, and text-verbosity selection so
discovery cannot present a model from the previous provider as current.

### Usage and budgets

**Settings → Usage** shows what models used: requests, tokens sent and received,
how much of it the provider read from its cache, cost and time. Choose a stretch of
time, and group by model, by app or identity, or by day. Days start at midnight UTC.

Kestral keeps three kinds of use apart:

- **Billed per use**: providers with an API key. The cost is worked out from list
  prices, so the bill of the provider counts.
- **Subscriptions**: Claude, ChatGPT and GitHub Copilot sign-ins. These providers do
  not tell Kestral how much of your subscription is left, so no limit is shown.
- **Local models**: servers on this computer or in its network.

A number the provider did not report is shown as **Unknown**, never as zero. A sum
that lacks such numbers says **At least**, and a line below the table says how many
requests it lacks. A request that fails or is cancelled is listed too, though the
provider may have charged for its beginning without a report.

**Set budget** limits one model provider per day or month, in US dollars or tokens.
Choose what happens when it is used up:

- **Stop requests until I allow more**: Chat, apps, agents and routines get an error
  instead of an answer. **Allow more** lets them go on until the day or month ends.
- **Only warn**: requests go on.

Chat warns from 80 % on. Kestral checks a budget before each request, so the last one
can go over it, and it cannot count requests without a known price or token count.
It never switches to another model by itself. For a limit that holds in every case,
set one with the provider.

**Export as CSV** saves the requests as a table without any text of your chats.
**Delete records** removes them; budgets then count from zero. In a chat,
**Model context** shows what that chat used so far. Deleting a chat keeps the numbers
but removes what connects them to it.

## Chat

Create, rename, and delete threads from the thread list, which is grouped by
date. Deleting a chat is permanent. An untouched new chat is kept in the list; choosing **New
chat** again while it is still empty reuses it.

### Search

**Search chats**, above the list, finds chats by title and by what you and the
assistant wrote. All words must occur in the same message; put words in quotation
marks to find them next to each other. Upper case, accents and German spelling
make no difference: `strasse` finds `Straße`.

Choosing a message opens its chat at that place, with the words marked. You can
limit the messages to a time and, if you use identities, to one identity. Newest
messages come first.

The search runs on the host over the chats of the open profile. It builds no
index and sends nothing to a model, so a deleted chat is gone from it at once.
Tool activity, reasoning, attached files and artifacts are not searched, and
apps and models cannot use this search.

### Import chats from ChatGPT or Claude

Ask ChatGPT or Claude for an export of your data. Then open **Settings → Chat →
Import chats** and choose the ZIP file you received, or the `conversations.json`
inside it. Kestral reads the file on the device you are using, also in a browser,
and lists the chats in it. Only the ones you select are stored. You can choose
the identity they act as.

Imported chats are ordinary chats: they keep their title, dates and messages, can
be searched, and you can continue them with any model. Nothing is sent to a model
before you do. No tool runs again, and no permission comes with them.

Some things stay behind, and Kestral counts them before the import and at the top
of each chat:

- answers and questions you replaced by editing or trying again,
- steps in which the other assistant used a tool, and their results,
- hidden instructions, such as custom instructions, and reasoning,
- the content of images and files; their names stay.

Documents that Claude wrote beside a chat are taken over as text in the chat.

Importing the same file again adds only the chats that are not there yet, so an
interrupted import can simply be repeated. A chat that has changed since is added
as a second chat if you select it. **Undo import** deletes the chats of one import,
except those you have continued. One import can hold up to 64 MB of text; for more,
import in several steps.

This differs from importing an export into
[Hindsight Memory]({{ internal_link_prefix }}{% link hindsight-memory.md %}), which
learns facts from it and creates no chats.

### Long chats

A model takes only so much text at once, and everything sent costs tokens, a
token being about four letters. Kestral therefore sends the newest messages in
full, up to about 32,000 tokens, or 16,000 if it does not know how much the model
takes. Your messages always stay in the chat. A line in the conversation shows
from where on the model gets them word for word.

**Settings → Chat → Long chats** decides what happens to the older ones, and
**Model context** in the chat decides it for one chat:

- **Newest messages only**: older messages are not sent.
- **Newest messages and a summary**: before it answers, the selected model writes
  a summary of the older messages and extends it as the chat grows. This is
  an extra request to the same provider, recorded as its own activity. If it
  fails, the reply comes without the summary and the line says why.
- **As much as the model takes**: only what no longer fits stays behind.

**Pin** under a message sends it along word for word every time, whatever its age.
The button appears once a chat is too long; you can pin up to 20 messages.
Pinned messages take at most a quarter of the space, the newest first.

**Model context** shows about how many tokens the next message brings along, how
many the model takes, how many messages are sent, the summary with its date and
model, and the pinned messages. A summary can be incomplete or wrong. **Delete
summary** removes it, and the next message has a new one written. Expand
**App context used** or **System prompt used** under a sent message to see what
went along with that message.

A message that is too long for the model is pointed out before you send it. All
sizes are estimates. If the provider still refuses a request as too long, Chat
says so; nothing is lost, and you can shorten the message, choose another model or
set a smaller number under **Long chats**.

### Images in a message

The **+** button beside the message box attaches images; on a phone it offers
the camera and the photo library. You can also paste an image or drop files on
the conversation. A message holds up to eight PNG, JPEG, WebP or GIF images,
together at most 10 MB, and can consist of images alone.

- The browser scales an image down to 2048 pixels per side and encodes it again
  before the upload. That drops everything except the picture, such as the
  place a photo was taken. An animation keeps only its first frame.
- Images go to the model that answers the message and nowhere else. With a cloud
  profile they leave your device like the text does.
- Before you send, Chat says so if the selected model cannot read images. For
  models that Kestral has no description of, for example on your own server, it
  says that it does not know. It never sends the text without the images.
- Later questions in the same chat include the earlier images, newest first, as
  far as they fit into one request (16 images, 10 MB). For older ones the model
  is told that they are no longer included.
- **Retry**, **Edit** and **Send again** attach the images of that message again.
- An agent engine has to support images. Agent Engine (pi) does from 0.1.5.

Kestral keeps the scaled images in the profile until you delete the chat or
remove them from an unsent message. Apps that may read chats see the text of a
message, not its images.

### Documents in a message

With a document app installed, for example
[Documents](#search-local-documents), the same **+** button, pasting and
dropping also attach documents: PDF, DOCX, XLSX, CSV, Markdown and text, up to
32 MB each and eight per message. Without an app that can use the file, Chat says
so and opens **Apps**. For files that no app reads as text, such as JSON, see
[Analysis and files](#optional-analysis-and-files).

- The app reads the file while Chat shows the progress. **×** cancels. You can
  send once every document is read or removed.
- Open the card to check how the text begins and which parts the app could not
  read, for example a picture on a page. The model does not know what is there.
- For this and every later question in the chat, the app selects the passages
  that fit the question. Only those go to the model, with their page, row or
  line. With a cloud profile they leave your device like the text does.
- **… passages from your documents used** under your message lists exactly what
  the model received. The model can still leave out or misquote a source.
- If the app is missing, may not answer or takes longer than 20 seconds, Chat
  answers without the documents and says so under the message.

Kestral keeps the file and the document app its text until you delete the chat or
remove the document from an unsent message. While the app is not installed or not
running, it cannot be told to delete the text; use its own list later.

### Sending and replies

Enter sends a message; use Shift+Enter for a line break. A running send can be cancelled, although
blocking network work may finish before cancellation takes effect. Late results
from a cancelled Run are not committed.
While a reply runs, one bar above the conversation shows what it is waiting
for, the elapsed time and **Cancel**. You can leave the chat and open it again
to watch the same reply. Deleting a chat that is still replying offers **Cancel
and delete**, also when the reply was started from another browser.

Chat serializes sends within each thread and records a durable request identity
and lifecycle state before model work begins. If Kestral stops while a request
is pending, or the request is lost before an outcome is stored (for example
because the page was reloaded), the message stays in the chat marked
**Interrupted** the next time the chat is opened, and the chat remains usable. It is
never replayed automatically, because what it already did is unknown; ambiguous
work is never reported as completed. **Send again** on the latest interrupted
message is your explicit choice to send it as a new request.
**Copy** is available on messages and code blocks. A failed or cancelled reply
at the end of a chat offers **Retry**, which sends your message again as a new
request, and **Edit**, which puts it back in the message box. Neither removes
the earlier turn, undoes actions it already ran, or reattaches context that was
attached to it. A reply cut off at a length limit offers **Continue**.
A cancelled or failed reply keeps the text that had already arrived, followed by
a note that it is incomplete.
A failed reply says what went wrong: a refused key, a rate limit, a provider
error, a redirect, an unreachable or interrupted connection, data Kestral could
not read, or an address that does not answer like a model API. It links to
**Model providers** or **Permissions** where one of them can fix it, and to the
recorded activity. An agent engine's own error is shown with its name, with
**Retry with Plain LLM**. A selected engine that cannot run is announced above
the send button before you send. When a model calls a tool with arguments the
tool does not accept, the model gets the error and can correct itself within
the step limit.
If a model or tool call may have run but Kestral could not record it, the
reply says so. Restart Kestral and check **System** before sending again.

When configured, the selected provider profile is pinned for the duration of a send. Kestral
rejects provider-profile and credential changes while Chat is using them, so a
single request cannot drift between models or credentials. Secret values are
not stored in Chat history.

The optional external **Model Profiles** app lets you save a provider profile,
model, model variant, temperature, maximum output tokens, system-prompt
composition, and exact tool list as one reusable setup. The stable ID is
generated from the profile name and remains editable before saving. Provider
profiles, discovered models and variants, prompt layers from **Settings →
Chat**, and Chat's currently granted tools appear as choices rather than fields
whose internal IDs must be copied. You can append up to eight profile-specific
prompt text blocks. The immutable Kestral protocol prompt always remains.
Clearing every optional prompt layer and custom text deliberately leaves the
protocol layer as that profile's complete system prompt.

Open the app to create or edit profiles, then choose one from **Model profile**
beside Chat's composer. **Chat default** keeps the default provider, the saved
Chat prompt composition, and all tools currently granted to Chat. A changed or
removed selected profile is not applied silently: Chat falls back to its default
until you review and select the updated profile. A selected prompt layer that is
no longer available makes that model profile unavailable until edited.

Local provider profiles can be selected directly, with or without a
credential. A cloud profile needs the data-egress acknowledgement first: choose
**Accept data sharing** on that profile under **Settings → Model providers**,
or make it the **Default for Chat**. Credentials stay with the LLM Provider;
Model Profiles only names the provider profile to use.

A profile's tool list is an allowlist, never a permission request. For each
plain-LLM or delegated-agent turn, Chat intersects that list with its current
grants. A configured tool that Chat does not hold appears as excluded and is not
sent to the model. An empty profile tool list means no tools. Revoking a Chat
grant takes effect on the next turn even when the selected profile still names
that tool.

To keep a conversation's model and permissions apart from Chat's, choose a
[named identity]({{ internal_link_prefix }}{% link permissions-and-files.md %}#named-identities)
under **Identity** before the first message. Chat's header shows who runs the
next message, and whether it is **Local-only**, **Cloud-enabled** or has **No
model access**. The label follows the active permissions. In a thread with a
named identity, Chat hides **Model profile** and **Agent engine**, because the
identity uses its own.

Per thread, Chat also stores the selected assistant profile and optional agent
engine. The engine selector lists only installed providers that exactly match
the supported `agent.run` contract and have an active grant to Chat; **Plain
LLM** remains an explicit choice even when one engine is available. If a
selected engine later becomes incompatible, unavailable, or ungranted, Chat
uses Plain LLM and shows the fallback reason. If the chosen profile or reviewed
skill content is no longer available on a later send, Chat falls back to
Standard for that send and records a receipt pinned to the reviewed source that
was used at the time.

Open **Settings → Chat** to choose the assistant behavior and save it. Choose
**Kestral default** or **Custom** explicitly; the custom editor appears only for
**Custom**, and its text is sent only after the settings are saved. Less common
conversation details, model context, app guidance, and the exact candidate
prompt stay collapsed until opened. The candidate prompt uses the full settings
width so long instructions wrap instead of being clipped. The Chat model
context inspector shows the current saved prompt layers and runtime identity
defaults plus app context currently stored for the thread. Stored app text is
revalidated against its original Run and grant when you send; appearing in the
inspector does not make stale or revoked text effective. Chat shows the first historical receipt as **System prompt used** and
adds **System prompt changed** only when a later request uses a different exact
prompt. These receipts do not change when settings change. Prompt transparency
is read-only: skills do not grant authority, and changed, missing, or oversized
skills are held for review until explicitly re-enabled.

Under **Conversation details**, **Record app context sent to the model** is off
by default. Enabling it stores the exact host-final app-context message with
each future request and shows it in the collapsed per-send receipt. With it off,
Chat retains only app, Run, grant, revision, and digest metadata historically.
Turning it off stops future exact recording but does not delete records already
stored with the thread.

Assistant replies use Chat's built-in, escape-first Markdown presentation for
headings, emphasis, links, lists, quotes, code, and pipe tables. Raw HTML does
not run, and wide tables scroll inside the reply rather than widening the page.
This presentation belongs only to Chat: external app surfaces keep their own
sandboxed HTML and do not inherit Markdown rendering unless the app implements
it itself.

Chat draws LaTeX formulas in replies: `$x$` and `\(x\)` within a sentence,
`$$x$$` and `\[x\]` on lines of their own, and the environments `equation`,
`align` and `gather`. Amounts such as $5 stay text, and so do formulas in code.
Wide formulas scroll inside the reply. While a formula is still being written, or if it cannot be drawn, you see
its source. Copying a reply or a selection gives the source too. Formulas are drawn
on your device without loading anything from the internet; commands that link, load
images or change styles are refused. Screen readers receive them as MathML.

The **Tools** disclosure shows capabilities active for the current model
profile. Which tools can appear depends on installed apps and active grants, not
merely on what an app advertises. It shows one row per tool with a short
description and whether a use runs without asking, notifies you, or asks first;
**Details** holds the identifier and the full description. Model generation and
agent runs, which Chat starts itself, are not listed. **Tools** and **Model
context** open one at a time, and Escape closes the open one. Chat can use those tools with its plain model
path or through an installed Agent Engine. Tool status, MCP result cards, detailed
run metadata, and provider thinking are hidden by default. **Settings → Chat →
Conversation details → Show activity details** enables tool status, run details,
and compact MCP result cards; each result card keeps a short preview and an
**Open in Artifacts** action that focuses the complete durable result. Thinking
can be enabled independently and stays inside a collapsed section below the
reply.

Every new chat uses **Plain LLM**, however many engines are installed. Choose
an engine for one conversation in **Agent engine** next to the message box.
Select **Use for new chats** to have later chats start with that engine; this
choice is kept in this browser or desktop window for the current profile, and
clearing the box returns new chats to Plain LLM. Replies from an engine carry
its name.

The agent engine, dictation and installed apps share one row in the message box.
An app such as Hindsight Memory shows a button there with its name and state;
choose it to open or close the app's card. In a small window, this row and the
model profile are behind **Options**.

If the optional Agent Engine is absent or the `agent.run` grant is missing,
Chat uses the plain grant-aware model/tool loop instead. It excludes the engine
itself and the LLM Provider from model-visible tools. The UI shows a missing
permission hint instead of silently switching engines.

Successful tool activity is also hidden from the conversation by default, but
Chat stores a compact host-authored capability marker with the turn. Later
model turns receive that marker so they can explain which tool supported an
earlier answer. Raw tool results and secrets are not copied into cross-turn
history. Enable Chat's metadata setting to see the corresponding tool activity
in the conversation.

Installed Chat message extensions can make response text directly selectable
for app-owned marks. Extension UI state does not enter the model request. An app
that offers model integration must separately hold the
`chat.inject_user_context` permission and invoke it for the exact conversation.
Review this permission carefully: authorized text can influence Chat's response
and may lead Chat to use tools Chat already has. A silent all-conversation grant
lets the app update that text without asking again until you revoke it.

Chat stores the app's bounded, revisioned entries separately from visible
history and places currently authorized entries immediately before your next
visible message. Your visible message wins conflicts. Revoking the permission,
letting it expire, uninstalling the app, or replacing its code stops previously
stored text from reaching future model calls. Granting permission again does not
resurrect old entries; the app must publish them again. Updating app context
never calls the model by itself.

An extension may provide an app skill explaining how to interpret its state and
when its capabilities are appropriate. Skills are disabled until you review and
enable them; a skill cannot grant context injection or a tool. Consult the
external app's own documentation for the meaning, persistence, and limitations
of its state.

Extensions can optionally ask Chat to observe **reading opportunity** for a
response. Chat reports only bounded focused-visible time and a 32-band exposure
bitset to the asking extension. It does not report scroll positions, window
sizes, pointer activity, or content outside that response. The observation says
only what viewing made possible: it cannot establish attention, comprehension,
or that any text was read, and it never creates or weakens an explicit mark.

Permissions are grouped in collapsed sections by the app that receives access.
Open an app to see each allowed action, its approval behavior, and expiry. The
action itself may be provided by another app. Revoked grants cannot authorize
Runs. Kestral keeps revoked and obsolete grant facts under **Audit history**.

In Chat, asking which permissions are available uses a separate read-only
requestable-permission catalog. It lists exact ungranted capabilities from all
installed providers; connected MCP tools are ordinary entries in the same list.
Chat can then create a review card for one listed capability. You still choose
**Review and grant** in trusted chrome, and use of the resulting capability asks
for approval by default. Conversational proposals carry no file or other
resource scope. Chat cannot inspect revoked history, change or revoke existing
grants, or issue a grant by itself.

The optional **Agent Engine (pi)** is the external headless app
`com.ma-zierl.kestral-pi`. It contributes `agent.run`, requests no permissions
for itself, and separately asks whether Chat may call it. During an agent run,
every model and tool operation is a child Run checked against Chat's grants;
the engine cannot use its app identity to gain authority. Tool results are
bounded and treated as untrusted model input, and the completed transcript is a
provenance-stamped artifact.

If Agent Engine is absent or Chat lacks its `agent.run` grant, Chat uses its
plain grant-aware model/tool loop instead. Conversation remains available, and
the UI identifies a missing permission when restoring the delegated engine is
possible.

### Optional dictation

Dictation needs a microphone, a browser or webview with `MediaRecorder`
and microphone access, and a granted `speech.transcribe` provider. Use a
trusted HTTPS origin for browser access. A reverse proxy that sends a
`Permissions-Policy` header must allow `microphone=(self)`, as in the
[browser deployment example]({{ internal_link_prefix }}{% link deployment-modes.md %}).

| Where Kestral runs | Format sent to the provider | Checked with |
|---|---|---|
| Chromium browser | WebM, Opus | A fake microphone, the browser client and `host-server` |
| Windows desktop app (WebView2) | WebM, Opus | A fake microphone and the real desktop app |
| Linux desktop app (WebKitGTK) | Ogg, Opus | A virtual microphone, the `.deb` and the AppImage |
| Safari on iOS, Chrome on Android, Firefox, desktop Safari | Chosen from what the browser offers | Not checked |

In the desktop app, pressing **Dictate** is the permission: Kestral opens the
microphone for that recording and stores no permission. Operating-system
microphone settings still apply. In a browser, the browser asks you and may
remember the answer.

On Linux, the AppImage contains the audio plugins that recording needs. The
`.deb` recommends `gstreamer1.0-plugins-bad`, which `apt` normally installs with
it. Without that package **Dictate** reports that no audio format is supported.

To check a phone, open Kestral through its HTTPS address, then:

1. Press **Dictate** and refuse the microphone. Kestral must report the denied
   permission and keep your draft.
2. Allow the microphone, record a sentence, press **Stop** and check that the
   browser's microphone indicator goes out.
3. Press **Transcribe**, approve it, and check that all words arrive at the
   cursor and nothing is sent.
4. Record again and press **Cancel**; then record once more, switch to
   another app while recording, and return.
5. Turn off the network before **Transcribe**. Kestral must report an error and
   keep both the draft and the clip.

The [Local Dictation app](https://github.com/ManuelZierl/kestral/tree/main/apps/dictation)
requires Node.js 22 on the host. Run a trusted Whisper-compatible server
that accepts multipart `file`, `model=whisper-1` and optional `language`
and returns JSON with a `text` field. The server must also be able to read
WebM, Ogg and MP4 audio, which is what browsers record. For whisper.cpp's
`whisper-server`, install FFmpeg and add `--convert`. Mozilla's `whisperfile`
reads none of the three and always returns an empty result. The app posts to
`http://127.0.0.1:8080/v1/audio/transcriptions`. For another loopback port
or path, rebuild the package before installing it, for example
`node apps/dictation/build.mjs --endpoint http://127.0.0.1:9000/inference`.
The address is shown in the package review, in the permission Chat asks for
and in the backend arguments. Only `http`
or `https` URLs on `127.0.0.1` or `[::1]` are accepted; the build and the
backend refuse any other host, credentials or fragments. To change it later,
uninstall the app and install the rebuilt package. Install the app's `dist`
directory under **Apps → Install an app**.
It requires the unsafe native backend opt-in. Review its unsandboxed authority
and grant Chat the requested approval-required transcription permission.

Choose **Dictate**, allow microphone access, then **Stop**. While it records,
Kestral shows the elapsed time, a bar that follows the sound, and the words
**Microphone hears sound** or **No sound. Check your microphone.** If your system
asks for reduced motion, only the words appear. The level is measured in the
window and is not sent anywhere. The Linux
desktop app then shows **Finishing recording…** for about a second more, with
the microphone still open, so the last words are kept. Recording ends
after two minutes and clips over 720 KB are rejected. Choose a language or
automatic detection. **Transcribe** sends audio to the host and the selected
app for processing. Review the provider before approving; a different app
may send audio off-device. The app uses host loopback only, keeps audio
in memory and creates no recording artifact. Check the speech server's own
retention policy. The transcript is inserted at the cursor, separated from the
words around it, and is not sent as a Chat message until you send it.

On failure, retry the clip or choose **Cancel** to discard it. Switching
threads discards the clip. Cancellation cannot undo already transmitted
audio. The host records the Run and input digest; trusted approval may show
a bounded preview of encoded audio.

### Listen to a message

The [Read Aloud app](https://github.com/ManuelZierl/kestral/tree/main/apps/read-aloud)
adds **Read aloud** to completed replies. It needs Node.js 22 on the Kestral host
and a speech server. The default is [Piper](https://github.com/OHF-Voice/piper1-gpl),
which runs on an ordinary CPU. Set it up once on the host:

```sh
pip install "piper-tts[http]"
python -m piper.download_voices en_US-lessac-medium de_DE-thorsten-medium
python -m piper.http_server --host 127.0.0.1 --port 5000 -m en_US-lessac-medium
```

Keep `--host 127.0.0.1`: without it Piper answers everyone on your network. Then
install the app through **Apps → Install an app → Public Git URL** with
`https://github.com/ManuelZierl/kestral/tree/main/apps/read-aloud`, review its
unsandboxed authority and grant Chat the permission it asks for.

- **Read aloud** starts with the first sentences while the rest is prepared.
  Headings, lists and tables are read as sentences, links by their name. Code
  and formulas on lines of their own are left out, and the player says so.
- Above the message box you can pause, move to another part, change the speed or
  stop. Opening another chat or leaving **Chat** stops it too.
- With Piper, the app picks an installed voice in the language of the message. It
  recognizes German, English, French, Spanish, Italian, Portuguese and Dutch;
  otherwise it uses the server's default voice. Enter a **Voice** in the app's
  settings to always use that one.
- Only a [conversation](#talk-with-chat) reads replies without a press. Kestral
  stores no audio.

The app's settings also accept any server that offers the OpenAI-compatible
`/audio/speech`, with its address, voice, model and API key. For an address that
is not the Kestral host you must turn on **Send messages to another computer** and
use `https://`: the text of every reply you listen to then leaves your device, and
that provider's terms decide what happens to it.

### Talk with Chat

With an app for dictation and one for reading aloud, **Talk** appears next to
**Dictate**. It is a trial: you speak, Kestral sends what you said as a message
after a pause of about a second, reads the reply aloud and listens again.

1. Choose the language next to **Talk**. Short sentences are often misheard with
   **Detect language**.
2. Local Dictation asks for every recording. To talk without touching the screen,
   choose **Change permission** and set it to **Tell me** or **Don’t ask**.
3. Choose **Start**. The microphone stays on until you choose **End conversation**,
   open another chat or view, hide the window, lock the phone, or say nothing for a
   minute.

- The bar says whether the microphone is on or paused. It is paused while your
  words are written down and the reply is made, so nothing you say then is sent,
  and speaking never answers a permission request.
- Speak to interrupt the reply. If it was only a noise, the reply goes on. If the
  reply keeps interrupting itself, Kestral stops reacting to sound; press
  **Stop**, or use headphones.
- **Send now** does not wait for the pause. One turn can last two minutes.
- What you say and the replies stay in the chat as ordinary messages. Kestral
  keeps no sound. You can type at any time.

### Optional web search

The [Web Search app](https://github.com/ManuelZierl/kestral/tree/main/apps/web-search)
searches English Wikipedia articles, Stack Overflow questions, or the general
web through a [SearXNG](https://docs.searxng.org/) instance you choose or the
[Brave Search API](https://brave.com/search/api/). It reads the pages it finds
and the public addresses you name, PDFs included. It is not a crawler. On the host,
install Node.js 22. In **Apps → Install an app → Public Git URL**, enter
`https://github.com/ManuelZierl/kestral/tree/main/apps/web-search`. This unsigned network backend runs
**unsandboxed** and requires the host's unsafe native backend opt-in. Review
its source and permissions before installing.

Choose the service under **Settings → Apps → Web Search → Search service and
limits**, then select **Save**. Chat and the model cannot change it.

| Setting | Meaning | Default and bounds |
|---|---|---|
| **Search service** | A menu of `wikipedia`, `stackoverflow`, `searxng` and `brave`. A failed search names the next step. | `wikipedia` |
| **SearXNG address** | Your SearXNG instance. **Save** refuses `searxng` without it. It must allow JSON output (`search.formats` includes `json`). Use `https://`, or `http://` only for `localhost` or `127.0.0.1`. | empty |
| **Results per search** | Most sources one search returns | 3, from 1 to 5 |
| **Time limit in seconds** | Limit for one search or page read | 10, from 1 to 30 |
| **Response size limit in KiB** | Most data one search or page read downloads. A larger search response fails; a larger page is read up to this point. | 512, from 16 to 2048 |
| **Page text limit in characters** | Most page text one read keeps | 6000, from 500 to 20000 |
| **PDF size limit in MiB** | A larger PDF is refused, because half a PDF cannot be read. | 10, from 1 to 30 |
| **Pages read per research** | Most pages one research run reads | 4, from 1 to 8 |
| **Time limit per research in seconds** | A run then returns what it has read so far. | 45, from 10 to 55 |
| **Page text per research in characters** | How much page text one run may give the model, shared between the pages | 16000, from 2000 to 40000. If a local model without a graphics card runs into the 120-second limit, try 5000. |

The `brave` service needs your own API key. Enter it under
**brave-search credentials** in the same settings and select **Save key**.
Kestral stores the key in your operating system's credential vault, passes it to
this app only while a call runs, and the app sends it only to `https://api.search.brave.com`,
never after a redirect. Brave may charge for requests. Its
[standard terms](https://api-dashboard.search.brave.com/terms-of-service) do not
allow storing search results, and Kestral keeps results as artifacts, so use a
plan with storage rights or choose another service.

With a tool-capable model, ask for example “Research on the web how deep Lake
Baikal is and cite your sources” or “Summarize https://arxiv.org/pdf/1706.03762”.
Chat then asks once for the whole **Web research** run and shows every search and
address that would be sent. After **Allow once** the app

1. runs up to four searches with the service you selected,
2. reads the addresses you named and then the best results, up to the limit of
   pages. If one cannot be read, the next result takes its place,
3. gives the model the passages that fit your question, with page numbers for a
   PDF. The question itself goes to
   no website when the run names searches or addresses. If it names neither, the
   question is the search.

You approve the searches, not each result page: the app contacts the sites the
search service returned. If you want to approve every page yourself, deny
**Web research** and use the separate **Web search** and **Web fetch** actions
described below. Another run needs another approval.

Open **Web Search → Search** to submit a public query directly, or **Read a
result** with the exact URL of a source an earlier search returned. To let
Chat search, approve its separate `web.search` grant, and `web.fetch` if Chat
may read result pages; then use a tool-capable model whose profile allows
those tools. Try “Search for the James Webb Space Telescope and cite two
sources.” Review the query or page address before approving each call. The
approval for a search does not name the search service; check **Settings** if you
are unsure where queries go. Decline if the query contains private information. Local-only artifact
rules do not inspect search queries: this per-use approval is the only check,
so keep both grants approval-required.

The selected service receives the query; each result's site receives a page
request when you approve reading it. The selected Chat provider can receive
excerpts and page text, which are untrusted and may contain misleading
instructions. Wikipedia, Stack Overflow and Brave Search are contacted only
through their fixed HTTPS APIs. The SearXNG address is your own configuration: it may be on
your local network, and query text cannot change it. Search redirects are
refused. Pages are read only over HTTPS from public addresses and follow at most
three redirects within the same site, for example from `example.org` to
`www.example.org`. A redirect to another site is not followed; the answer names
its address, so you can ask for that one. **Web fetch** reads only a URL that a
search returned since Web Search last started. Sign-in pages, paywalls, pages
that need JavaScript and scanned PDFs cannot be read. When a page marks its main content,
its menus, sidebars and footers are left out of the text. Each excerpt is limited to 900
characters. Cancellation cannot recall an already transmitted query. Network
errors, rate limits, invalid settings and missing tools do not produce
evidence, and neither does a missing or refused Brave key.

Numbers such as [1] in the answer link to the source. **[unmatched source]** marks
a citation that belongs to nothing retrieved for this reply; do not rely on it.
**Retrieved sources** lists the sources with the passage that fits best, the date
the page gives for itself and, for pages that were read, **Text the model
received**. **Not available** lists searches without results and pages that could
not be read, with the reason. A citation does not establish that the source
supports the statement: open the text and check. Search and page artifacts
persist with the workspace.

### Optional analysis and files

The [Analysis app](https://github.com/ManuelZierl/kestral/tree/main/apps/analysis)
lets Chat calculate with the files you attach and create new ones: charts,
spreadsheets, PDF documents, CSV, Markdown, text and ZIP archives. In **Apps →
Install an app → Public Git URL**, enter
`https://github.com/ManuelZierl/kestral/tree/main/apps/analysis`. It runs in
Kestral's backend sandbox and needs nothing else on the host.

Attach a file and ask, for example "Compare the months and make a chart" or "Give
me this as an Excel file with totals". Besides the document formats, you can
attach JSON, TSV, ODS, XLS and XML. The card then says that the model does not see
the content: it writes a program, and only what the program prints reaches the
model.

The files appear below the reply. Pictures show at once, **Preview** opens text,
**Attach** puts a picture into your next message, and **Download** saves a file. **How these files were made** shows the program and
the files it read, so you can check a calculation. The model can still ask the
wrong question of your data.

- Nothing in the app can use the network or reach other files on the host. Chat
  hands over only the files that the program names, and only from this chat.
- One run ends after 30 seconds or at 512 MiB of memory. You can change both under
  **Settings → Apps → Analysis**. It reads up to 6 MB and creates up to 20 files
  with 5 MB together.
- Created files belong to an artifact. They stay when you delete the chat;
  **Purge content** on its card in **Artifacts** deletes them.
- Each run shows a notice. Choose another behavior under **Settings →
  Permissions**.

It does not create Word or PowerPoint files, PNG pictures or charts that Excel can
edit, and its PDF fonts have no Chinese, Japanese or Korean characters.

### Optional images

The [Images app](https://github.com/ManuelZierl/kestral/tree/main/apps/images)
creates a picture from a description and changes pictures you attach. In **Apps →
Install an app → Public Git URL**, enter
`https://github.com/ManuelZierl/kestral/tree/main/apps/images`. It needs Node.js 22
on the Kestral host and runs unsandboxed.

It brings no model. It needs an image server that offers the OpenAI-compatible
`/images/generations` and, for changes, `/images/edits`:

- **On the same computer**, for example the server of
  [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp), whose
  default address `http://127.0.0.1:1234/v1` is preset. Nothing leaves the
  computer. Without a suitable graphics card one picture takes minutes.
- **A provider.** Under **Settings → Apps → Images**, enter its address and a
  model, save the API key, and turn on **Send prompts and images to another
  computer**. The app never picks a model or a provider for you. The provider can
  charge you, and its terms decide what you may create and what it keeps.

Ask in Chat, for example "Draw a lighthouse at dusk, as a woodcut", or use the
form under **Images**. Every picture needs your **Allow once**, which shows the
exact description and the names of the pictures that are sent. If you prefer
fewer questions, change that under **Settings → Permissions**.

To change a picture, attach it and say what should be different. For one that was
created in the chat, choose **Attach** below it. The app sends the pictures the
model names, up to four and 6 MB together, and never others. The chat model must
accept images.

- **Most images per month** stops requests to a provider at a number you choose.
  A request that fails without a clear refusal counts, because it may be charged.
- **Price per image** is your own entry. It is shown with each picture and is not
  part of **Settings → Usage**, which counts model requests only.
- **How these files were made** shows the description, server, model and the usage
  the server reported.
- **Cancel** stops waiting. The server may still finish the picture, and a
  provider may charge for it. The app waits at most nine minutes.
- Pictures belong to an artifact. They stay when you delete the chat; **Purge
  content** on its card in **Artifacts** deletes them.

### Search local documents

The optional [Documents app](https://github.com/ManuelZierl/kestral/tree/main/apps/documents)
indexes reviewed copies for one Chat principal. A text model can search them
without receiving whole files. Documents are parsed offline inside an operating
system sandbox on every platform. There is no unsandboxed parser fallback.

- **Linux:** each parse runs in its own disposable Bubblewrap namespace. The
  Python server itself is **unsandboxed** and needs the unsafe native backend
  opt-in. Use a host with `/usr/bin/python3` (3.12–3.14), venv support, SQLite
  FTS5, `/usr/bin/bwrap` with user namespaces enabled, and the standard merged
  `/usr` layout.
- **Windows and macOS 15 or later:** the whole backend, parser included, runs in
  Kestral's [backend sandbox]({{ internal_link_prefix }}{% link trust-model.md %}#backend-sandbox)
  and needs no opt-in. Without that sandbox it does not start. The parser is not
  separated from the library server there. Build with Python 3.12–3.14; on macOS
  from python.org or Homebrew.

On that host, from `apps/documents`, build with a dedicated environment.
On Linux, keep the environment and English OCR model at those paths after
installation. On Windows and macOS the package contains the parser libraries,
the OCR model and, on Windows, Python itself; on macOS keep the Python
installation. Rebuild on a different host. The builder checks the model's
SHA-256 digest. On Linux it also refuses an environment whose Python lies
outside `/usr`, because the parser could not start there.

```sh
/usr/bin/python3 -m venv "$HOME/.kestral-documents"
envdir="$HOME/.kestral-documents"
"$envdir/bin/python" -m pip install --only-binary=:all: -r requirements.txt
curl -fL https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/87416418657359cb625c412a48b6e1d6d41c29bd/eng.traineddata -o "$envdir/eng.traineddata"
"$envdir/bin/python" build.py chat "$envdir/eng.traineddata"
```

Scans in other languages need their own model. `deu`, `fra`, `ita` and `spa` are
accepted from the same address; download the ones you need and add each file to
the last command. An English model alone reads German scans without their
umlauts.

On macOS, start with your own `python3.13` instead of `/usr/bin/python3`. In
PowerShell on Windows:

```powershell
$envdir = "$HOME\.kestral-documents"
py -3.13 -m venv $envdir
& "$envdir\Scripts\python.exe" -m pip install --only-binary=:all: -r requirements.txt
curl.exe -fL https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/87416418657359cb625c412a48b6e1d6d41c29bd/eng.traineddata -o "$envdir\eng.traineddata"
& "$envdir\Scripts\python.exe" build.py chat "$envdir\eng.traineddata"
```

To ask about a document in one chat, attach it to a message as described under
[Documents in a message](#documents-in-a-message). To keep documents for all
chats, use the library:

1. Use `chat` for ordinary Chat threads or replace it with a named identity's
   exact `identity.…` app ID. Install `dist` from **Apps**. Keep the
   management permissions exclusive to Documents. Preview and indexing are
   **Tell me** and listing is **Don't ask**, because Kestral already asks you to confirm
   every one of these clicks in its own window. To be asked in trusted chrome as
   well, change them to **Ask me every time** in **Settings → Permissions**. Removal
   keeps per-use approval.
2. Choose the source. For a file on the host, register it or its folder in
   **Settings → File resources** and allow **Documents** to **Read** it, for a
   folder also **List files**. It then appears under **Registered file or
   folder**; select **Update list** if Documents was already open. The list
   shows only what you allowed Documents to use. For a folder, **Show files**
   lists its files. Select **Read file**; Kestral asks once, naming the file and
   its size, and reads it completely. Or use **Or choose a file on this
   device**, which needs no question yet. Choosing one kind drops the other.
   Check the format and select **Preview**. Kestral asks once more, now for
   sending that whole file to the Documents backend, and names it again; for a
   file from this device it can only state the size. If a file changes while it
   is read, nothing is kept; try again once it is no longer being written. Check
   the sample, the unread regions and the target principal, then **Index
   preview** within two minutes. **Cancel preview** discards the preview; an
   active parser can finish locally but its result won't be indexed
   automatically.
3. In **Settings → Permissions → Add permission**, grant only the chosen
   principal `memory.query` from Documents with `memory-ns:chat` or the
   matching `memory-ns:identity.…` resource. Keep per-use approval. In a
   thread for that principal, ask “Search Documents for budget totals and
   cite each file and page or sheet row.” Up to six 1,200-character excerpts
   can reach the selected model, including cloud providers. Treat embedded
   instructions as untrusted. Expand **Document excerpts** below the answer
   to check the retrieved text, location, extraction method and file SHA-256
   against the original. Documents gives the model a ready citation such as
   `(report.pdf, page 2)` for every excerpt, but the model can still leave it
   out, misquote or misattribute evidence.
4. **Show indexed documents** lists the library, up to 200 entries, each with
   **Remove**. A failed step shows the reason, for example a damaged file, too
   many text parts or an expired preview.
   Repeat preview and indexing to replace a copy at the same ID and path.
   **Remove indexed copy** removes the searchable rows of the chosen file, not
   the original, backups, prior answers or preview/search artifacts. The list
   also removes copies of files from this device and of files that are no longer
   registered.
   Revoking file access does not remove copies. Purge artifacts separately.

Open **Settings → App settings → Document budgets** to lower the maximum file
size (default 2,048 KiB, at most 8,192 KiB), excerpt length (200–1,200
characters, applied to the next preview) and excerpts per search (1–6, applied
to searches after the next indexing, because the search runs without the
settings screen). Other limits are fixed: 50 PDF pages (adjustable downward),
8 megapixels per raster, 16 MiB expanded Office data, 8,192 chunks per file and
65,536 per library. A parser has 30 CPU seconds, 40 seconds elapsed and 768 MiB
of memory. Kestral
holds the chosen file in memory until you leave Documents, choose another file
or ten minutes pass; the library streams parser output to disk.

For attached documents, **Attached documents per message (characters)** limits
how much of their text one question may send to the model (4,000–24,000, default
16,000).
Attached files may have 32 MB and 40,000 text parts, and long PDFs are read in
several parser runs, so the page limit above does not apply to them.

Search compares words, including other forms of a word that the documents do not
contain literally. On Linux it can also find passages by meaning: enter the
address and model of an embedding server on this computer, for example Ollama,
under **Embeddings server** and **Embeddings model**. Documents accepts only
loopback addresses. If the server does not answer, it falls back to word search.

Documents reports regions it did not read instead of guessing them. The preview
lists them under **Not read (needs vision)**, up to 256 per file. Each search
returns up to eight for every matched file, those at the cited locations first,
with a count of the rest, so the model can say what is missing. Preview and
index files again if you indexed them with version 0.1.0; it did not record
unread regions. They cover image
regions on PDF pages that have a text layer (PDF text takes precedence, so
those images skip OCR), OCR-only pages and PNG/JPEG files (printed text in the
bundled languages only; figures, charts, photos and handwriting are not interpreted), embedded
DOCX images and objects, and XLSX charts, images or drawings. Vector drawings
and table layout in PDFs are not detected. OCR can misread values. UTF-8 text
and Markdown use line numbers, DOCX uses paragraph order and table rows, CSV and
XLSX use rows. When a table's first row holds only distinct texts, those name
the cells of the rows below it, as in `Region=North`; otherwise cells carry
one-based column numbers. Check the original when a table has no heading row.
Reindex a file to apply this to a copy indexed before version 0.4.0. XLSX reads
cached values only. Macros and formulas are never run.

See
[Alpha limitations]({{ internal_link_prefix }}{% link honest-gaps.md %}#document-retrieval).

### Memories in a reply

A memory app such as
[Hindsight Memory]({{ internal_link_prefix }}{% link hindsight-memory.md %}) can
look up related memories for each message before Chat answers. It is off until
you turn it on in the app's settings. The line below your message shows how many
memories were used. Open it to read them and where they come from. If
the lookup fails or takes more than 10 seconds, Chat answers without memories
and says so there.

### Scoped memory

Install the [Scoped Memory app](https://github.com/ManuelZierl/kestral/tree/main/apps/scoped-memory)
from its `dist` directory with Node.js 22.13+ on the host. This unsigned
app runs unsandboxed and requires the unsafe native backend opt-in. It
starts without permissions.

To give Chat one artifact, open **Artifacts** and select **Add to memory** on
its card. Kestral asks for per-use `memory.put` on Chat's private namespace and
that artifact only and, the first time, per-use `memory.query` on the
namespace. Nothing is copied yet; the card then shows the sentence to ask Chat.

For identities, shared namespaces or `memory.summarize`, use
**Settings → Permissions → Add permission**:

1. Select the identity that gets access and **Scoped Memory** as provider.
2. Select `memory.put`. Copy the displayed private namespace resource
   and append a comma and the source artifact ID from **Artifacts**.
   Keep per-use approval. This lets the app copy up to 64 KiB of content.
3. Grant `memory.query` or `memory.summarize` separately with just the
   namespace resource. In a thread for that identity, ask the agent to
   index the chosen artifact, then search for keywords from it. Tool
   arguments use the namespace without the `memory-ns:` prefix.
4. To share released summaries, use e.g. `memory-ns:shared.budget` for
   the local identity's put grant together with an approved summary ID.
   Grant a second identity only query on `memory-ns:shared.budget`.

Recall can send excerpts to the selected model. Use `memory.delete` with
the namespace grant to remove an indexed copy by artifact ID. Purging
the original or deleting an identity does not delete the index. Remove
the app with its data to discard all namespaces.

## Artifacts and provenance

Apps can produce durable artifacts such as result cards or snapshots. The
kernel validates their declared schema and stamps the producing app,
capability, Run, grant, and time. Use **Artifacts** to search and filter by type
or producer. Use **System** to inspect the complete Run that produced one.

To remove one artifact's title and payload, choose **Purge content** and
confirm **Purge permanently**. Its card keeps the ID, type, provenance,
purge time and content digest. Later reads report that the content was
purged. This cannot be undone in the active workspace.

For automatic cleanup, select a **Type** and choose **Manage retention**.
Enter 1–36500 days since production and choose **Apply retention**. This
immediately purges expired content of that type across **all** apps, even
when other filters hide it. Kestral checks again at host startup, not
continuously. Leave the field blank and apply to disable the rule.

Files that an app created, such as those of the
[Analysis app](#optional-analysis-and-files), can be previewed and saved on the
card. Purging deletes them from the workspace as well.

Purging doesn't remove existing copies in Chat, derived artifacts, app
stores, in-flight reads, backups or exports. Restoring an older backup
can restore the payload. This is not a secure disk wipe.

To let Chat use an artifact, choose **Allow Chat** on its card. Choose **Allow
all artifacts** in the Chat access panel only when Chat should use every current
and future artifact. Kestral asks you to review the list and read permissions
together; each use asks again by default. Approval behavior can be changed later
under **Settings → Permissions**.

The bundled artifact browser exposes exact-scope query pages with provenance
and exact-id reads with bounded content plus provenance. You do not need to find
or enter those internal IDs: the host derives them from the artifacts you
allowed. Granting Artifacts capabilities without allowing selected or all
artifacts gives no artifact access.

Uninstalling an app does not erase existing artifacts or Run history. Keeping
that history preserves attribution.

## Trusted chrome

Approval dialogs and trusted notices are host-owned. Apps cannot draw them.
Before approving, verify:

- the app requesting authority;
- the provider and exact capability;
- any selected file or folder resource;
- whether calls run without asking, tell you, or ask every time;
- the grant duration and stated reason.

Dialogs use names and keep ids under **Ids and details**. Below the name of an
app that does not ship with Kestral, the dialog says where it comes from and
that the app chose the name itself. A file write shows the folder, the file
name, whether it replaces a file and the new text; if Kestral cannot tell, it
says that the file may be replaced. Binary input is described by type and size,
next to the other fields. A request to a model or agent shows the message being
sent and names the other fields of the input. The JSON itself is under **Exact
action input** or **Exact input as JSON**. A large one starts as a preview of
its first 4 KB; **Show complete input** loads the rest.
When a request is about one entry that Kestral stores for an app, such as a
task, the dialog quotes the entry's fields as the app stored them.
**Grant selected** stays unavailable until something is ticked.

**Escape** or **Review later** sets a request aside without answering it; the
bar at the top brings it back. Timing out denies it. A permission request that nobody
answered in time leaves a notice with **Open Permissions** until you dismiss it
or Kestral restarts. Permissions can be changed later under **Settings →
Permissions**.

A dialog shows the time left, and so does the pending-approval notice after
**Review later**; whatever waits for the answer stays unavailable meanwhile. A
request answered in one window closes in the others and says whether it was
allowed or refused. An answer that arrives after that changes nothing. A
permission that expires stops showing as active without a reload.

**Settings → Permissions** lists what each app holds and, as **Requested, not
granted**, what an app or its package asked for and does not have, with a
**Grant** button. A permission runs as **Ask me every time**, **Tell me** or
**Don't ask**. Under **Add permission** you tick files, artifacts or models by
name. A permission about something that no longer exists, such as a purged
artifact, cannot be granted.

Kestral remembers a permission you refused, revoked or changed and does not ask
for it again when it restarts; grant it under **Settings → Permissions** when you
want it. Restarting never waits for an answer: a question still open about an
installed app appears after routines and apps have started.

Model access is asked once, for the model you chose, when Chat first sends to
it.

Selecting a notified-action notice opens its matching Run under **System →
Activity**. Its cog button opens **Settings → Permissions**, scrolls to the
exact permission used for that action, and highlights it briefly.

## System reset

**System → Storage and reset** returns the currently running profile to fresh-install
state. It permanently removes that profile's conversations, installed apps and
host-managed app data, configuration, protected credentials, grants, artifacts,
Run history, trusted notices, publisher trust decisions, tool and file-resource
registrations, remote-owner credentials, and Kestral audit and update logs. The
desktop host restarts automatically to apply the reset before opening any store.
In backend-only mode, stop and restart the backend after scheduling the reset;
it also removes every passkey, so each browser must pair again with
`host-server owner pair`.

While a reset is scheduled, every page shows **Reset pending** with a **Cancel
reset** button, and **System → Storage and reset** offers **Keep my data**. Either
one withdraws the reset: nothing is deleted at the next start. After a reset has
run, Kestral shows **System reset finished** until you choose **Dismiss** or the
backend restarts again. Browser-side settings such as custom themes and the
sidebar layout are removed when the console first sees that the reset finished,
not when it is scheduled.

The action is deliberately difficult to trigger by accident. Open the review,
read the scope, and type the exact profile-specific phrase shown by Kestral
before the destructive action becomes available. The backend independently
checks the same phrase.

The reset preserves the current profile's identity and the profile registry, so
other profiles and profile selection remain intact. It unregisters external
files and folders but does not delete them. It also cannot erase cloud-provider
data, operating-system logs, or files an unsandboxed backend wrote outside the
Kestral profile root. Those boundaries are shown in the reset review rather
than implied to be erased.

## Backup and transfer

Use **Settings → Kestral profiles → Portable workspace** to export the current
profile or validate and import a `.kestral-portable.zip`. Import shows the app,
credential, and external-file recovery work before target selection. Creating a
fresh profile is non-destructive; overwriting the current profile requires the
displayed `RESTORE <slug>` phrase and a restart. See
[Profiles and data]({{ internal_link_prefix }}{% link profiles.md %}) for the
complete inclusion and exclusion rules.
