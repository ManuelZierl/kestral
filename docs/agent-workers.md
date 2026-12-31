---
title: Agent workers
layout: default
parent: Extending Kestral
nav_order: 2
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Agent worker protocol
{: .no_toc }

1. TOC
{:toc}

An `agent-worker` backend is the public, language-neutral host adapter for a
headless agent app. Kestral Pi is one implementation. The adapter is not a
kernel primitive: the worker has no kernel handle, credential, or ambient app
authority, and every model or tool callback is mediated as a child Run under
the initiating app's grants.

## Package contract

The package backend declares `kind: "agent-worker"`, `protocol_version: 1` or
`2`, and a checksum-pinned worker entry. Its manifest must declare one
`agent.run` capability and an `agent-transcript` artifact type, and nothing else
in protocol 1. Protocol 2 may add the
[reserved capabilities](#reserved-agent-capabilities). Running a task needs no
self-grants: authority comes from the app that invokes `agent.run`.

The host starts one worker process per invocation. Messages are
newline-delimited JSON on standard input and output. Unknown fields, malformed
JSON, an unexpected message order, or a protocol mismatch fail the invocation.
The worker must emit this first, with the version its package declares:

```json
{"type":"ready","protocol_version":1}
```

A worker that plans tool calls itself, instead of leaving that to a model, can
add `"tool_contracts": true`. It then also receives the
[tool contracts](#tool-contracts). Other workers see no difference.

The exact `agent.run` capability input may pin `profile`, `model`, `reasoning`,
`temperature`, and `max_output_tokens`. Its optional `tools` policy accepts
`exclude_providers` and an exact `allow_capabilities` list. The host applies
that policy to the initiating app's live grant-aware capability catalog before
starting the worker. The worker receives only the resulting tool definitions;
neither policy field can add authority.

## Reserved agent capabilities

An engine that runs its own native tools or keeps its own login declares
`protocol_version: 2`. Protocol 2 keeps everything above and lets the manifest
add any of these capabilities next to `agent.run`. The host defines their
effects and schemas. A package that changes them, or that declares one of these
names with another backend kind, is not installable.

| Capability | Effect | Purpose |
|---|---|---|
| `agent.approve-action` | `destructive` | Decides one native action. The host runs it as a child Run of the initiating app, so that app needs a grant for it. |
| `agent.account-status` | `read-only` | Reports the engine's login, billing source, model and quota as text. |
| `agent.connect` | `external-write` | Starts the engine's own sign-in. May take ten minutes. |
| `agent.disconnect` | `external-write` | Signs the engine out. |

`agent.connect` and `agent.disconnect` require `agent.account-status`, and one
`panel` surface must list all declared account capabilities as intents. Kestral
then shows **Account and billing** for the app under **Settings → Apps**. The
package requests ordinary grants on its own account capabilities. The four
capabilities take an empty input, except `agent.approve-action`:

```json
{"title":"Build","kind":"execute","command":"make all","paths":["/work/Makefile"],"details":{}}
```

The approval Run has no effect of its own. The engine acts only after the host
relays the answer, and a missing grant, a denial, a timeout or a failure all
reject the action. An action too large for the approval prompt is rejected
without asking, because you could not see all of it. A `silent` or `notify`
grant on `agent.approve-action` approves every native action of that engine
without a prompt.

An account answer has `state` (`signed-in`, `signed-out`, `unknown`),
`billing_source` (`subscription-quota`, `paid-usage`, `unknown`) and optional
`billing_detail`, `model`, `quota` and `notes`. Kestral labels it as reported by
the app and does not verify it. Runs are kept, so an engine should not report
names or addresses. Reserved capabilities are never offered to a model as
tools.

## Process isolation

With `authority_mode: "sandboxed"` the worker runs in the operating system's
[backend sandbox]({{ internal_link_prefix }}{% link trust-model.md %}#backend-sandbox).
It can read its payload, write scratch space that is discarded when it ends, and
use neither the network nor any other host file. That is sufficient for this
protocol, because models and tools are reached through the callbacks above. The
sandbox is established again for every invocation, and an invocation fails if
that is not possible. On Windows, concurrent invocations of the same package
share one scratch space.

With `"unsandboxed"` the worker keeps the operating-system account's file and
network authority and needs the owner's
[unsafe native backend opt-in]({{ internal_link_prefix }}{% link getting-started.md %}#agent-engine-opt-in).
A worker that starts an external command-line agent, as the example below does,
needs that mode.

## Optional Antigravity ACP example

The [Antigravity app](https://github.com/ManuelZierl/kestral/tree/main/apps/antigravity)
delegates tasks to the official CLI through
[Google's ACP interface](https://antigravity.google/docs/ide/extensions/acp/).
The CLI keeps its own Google login; Kestral never reads, stores or forwards it.
Direct Google AI Pro or Ultra inference is not available in Kestral, because
[Google limits it to listed apps](https://aistudio.google.com/docs/google-ai-plan-in-other-apps).
The Google AI connector is a separate Gemini API-key profile with its own bill.

1. Install the official CLI on the host and check `agy --version`. The example
   was tested with 1.6.2 on Linux without a Google account; quota reporting
   needs 1.5.22 or later.
2. From `apps/antigravity` run `node build.mjs /absolute/path/to/agy` with
   Node.js 22 or later. The generated `dist` package pins that path, not the
   CLI's contents.
3. Install `dist` from **Apps**. The unsigned package needs the unsafe native
   backend opt-in. It asks for two Chat permissions: one to start a task and one
   to run native actions. Keep both approval-required.
4. Open **Settings → Apps → Antigravity (external CLI)** and choose
   **Check status**. **Connect** opens Google's sign-in in the host's browser.
   Kestral on Linux cannot open that browser; run `agy login` in a terminal
   there, or `agy login --no-browser` on a server without a screen.
5. Select **Antigravity (external CLI)** as **Agent engine** in a thread. Do
   not use this cloud agent for local-only work.

**Disconnect** signs the CLI out for every program that uses it on that
computer account.

### Permissions

The task runs in a private workspace with `agy acp --process-per-session
--sandbox`. Kestral installs a hook there that makes the CLI ask before every
tool call, including calls its own settings would allow, and sets the mode that
asks before acting. Each question becomes an approval in trusted chrome that
shows the whole command and every path; other long values, such as file content,
are cut with a visible marker. Kestral only ever answers for one
action, never "always".

No task starts if the hook does not work in the host's shell, if the CLI does
not confirm the mode, or if its `toolPermission` is `always-proceed`. If the CLI
completes a tool call without asking, Kestral stops the task. That check comes
after the action, and an approved command can do anything your user account can
do outside the CLI's terminal sandbox.

### Billing

Kestral starts the CLI without any API key or project variable and requests only
the Google account login. A task is refused while the CLI's settings select an
API key (`modelProvider`), allow AI credits after plan quota (`useG1Credits`),
or cannot be read. When quota runs out the task fails; Kestral does not retry it
or switch provider. **Subscription quota** appears only when the CLI itself
reports plan quota. A Workspace or Google Cloud sign-in can be billed per use
and appears as **Not confirmed**.

### Sessions

The reply streams into Chat. The next message in the thread continues the same
CLI session and sends only the new text. An edited or branched thread, a changed
history (for example added context or a long thread that Chat shortened), a
failed or cancelled task, and a session the CLI dropped all start a new session
with the full conversation. Kestral keeps up to 20 workspaces for seven days in
the system's temporary directory, with a hash and session ID but no message
text. The CLI stores the conversations themselves under its own account
directory; disconnecting or uninstalling does not delete them.

### Check with your own account

Automated tests use a scripted ACP agent. No live Google account has been
tested. Before relying on this example, check on your own system:

1. **Connect** completes in the browser, and **Check status** shows
   **Subscription quota**, the model and the quota you see in `agy usage`.
2. A task that runs a command asks in trusted chrome. Denying stops it, and
   approving runs it once. Repeat this on Windows, where the hook uses `cmd.exe`.
3. A second message continues the session, and **Stop** ends a running task.
4. Quota use appears on your plan, not on an API key or credits. With quota
   exhausted, or an account without access, the task fails with an explanation.
5. **Disconnect** signs the CLI out, and the next task asks you to connect.

## Optional Action Scripts example

The [Action Scripts example](https://github.com/ManuelZierl/kestral/tree/develop/examples/action-script)
is an agent worker without a model in its loop. It runs a short script of tool
calls, checks the whole script before the first call, and saves its progress
after every step. It is experimental. Its README describes the language, the
limits, and what an evaluation with a small local model showed.

## Host commands

Every command has a unique non-empty `request_id`.

| `command` | Required fields | Purpose |
|---|---|---|
| `agent-run` | `request_id`, `messages`, `tools`, `max_turns` | Starts the job. Optional fields are `system_prompt`, `model`, and `reasoning`. The supplied tools are the initiating app's currently granted capabilities, not the worker app's authority. `tool_contracts` is present when requested. |
| `tool-result` | `request_id`, `target_request_id`, `tool_call_id`, `outcome`, `content` | Answers a worker tool request. `outcome` is `completed`, `refused`, or `failed`. `value` and `dispatched` are present when tool contracts were requested. |
| `llm-completed` | `request_id`, `call_id`, `response` | Answers a model callback with an assistant message, optional reasoning, and `finish_reason`. |
| `llm-failed` | `request_id`, `call_id`, `message` | Fails one model callback without fabricating a model result. |
| `approval-result` | `request_id`, `target_request_id`, `approval_id`, `approved` | Protocol 2. Answers one native action. `message` explains a rejection. |
| `invoke` | `request_id`, `capability` | Protocol 2. Runs one reserved account capability in a process of its own. |
| `cancel` | `request_id`, `target_request_id` | Requests cancellation of an active job. |
| `shutdown` | `request_id` | Requests orderly worker shutdown. |

A worker that can pass on images adds `"images": true` to its `ready` event.
User messages may then have `images`, a list of `{"mime_type", "data"}`. Treat
`data` as opaque and repeat it unchanged in the `llm-request` messages: it is
usually a reference such as `kestral-image:<sha256>`, which the host replaces by
the image right before the model call. A worker without that field is not started
for a conversation with images, so an answer never ignores them silently.

Messages use roles `system`, `user`, `assistant`, and `tool`. Tools use the
OpenAI-compatible function shape:

```json
{
  "type": "function",
  "function": {
    "name": "files__read",
    "description": "Read a registered file",
    "parameters": {"type":"object","properties":{},"additionalProperties":false}
  }
}
```

`max_turns` is an integer from 1 through 10. One job accepts at most 1,024
messages, 256 tools, and 128 tool calls per assistant message. IDs and ordinary
string fields are bounded to 16 KiB; message and tool-result content is bounded
to 2 MiB. The host separately caps model-visible completed tool content to 32
KiB and marks it as untrusted.

### Tool contracts

`tool_contracts` maps each supplied tool name to facts from the kernel:

```json
{
  "notes__read": {
    "provider": "com.example.notes",
    "capability": "read",
    "effect": "read-only",
    "condition": "requires-approval",
    "output_schema": {"type": "object"}
  }
}
```

`effect` is what the provider declares, not proof. `condition` is the least
interactive one among the initiating app's live grants for the tool: `silent`,
`notify`, or `requires-approval`. `output_schema` is absent when the provider
declares none. A contract is information for planning. It grants nothing, and
the kernel checks every use again.

Each `tool-result` then has two more fields:

- `value` is the complete result as JSON. It is not wrapped or shortened like
  `content`, and just as untrusted. It is absent for results over 1 MiB and for
  calls that did not complete.
- `dispatched` is `false` only when the provider's code was certainly not
  started, for example after a denied approval. With `true`, the call may have
  taken effect, also when its outcome is `refused` or `failed`.

## Worker events

| `type` | Required fields | Host behavior |
|---|---|---|
| `llm-request` | `request_id`, `call_id`, `model`, `messages`, `tools` | Invokes `llm.generate` through a caller-attributed child Run. `reasoning` is optional. |
| `tool-request` | `request_id`, `tool_call_id`, `tool_name`, `arguments` | Resolves the advertised tool name and invokes the capability through the full action path. |
| `agent-event` | `request_id`, `event` | Emits transient progress. `tool_call_id` and `tool_name` are optional. |
| `text-delta` | `request_id`, `text` | Protocol 2. Streams reply text to Chat. `completed` still carries the whole reply. |
| `approval-request` | `request_id`, `approval_id`, `action` | Protocol 2. Runs `agent.approve-action` for the initiating app and answers with `approval-result`. |
| `result` | `request_id`, `output` | Protocol 2. Answers `invoke`. The host validates `output` against its schema. |
| `completed` | `request_id`, `text`, `finish_reason`, `turns`, `transcript` | Proposes the final result and transcript artifact. `reasoning` is optional; `finish_reason` is `stop` or `max-turns`. |
| `failed` | `request_id`, `code`, `message` | Fails the invocation visibly. |
| `acknowledged` | `request_id`, `command` | Confirms `cancel` or `shutdown`; `target_request_id` is present for cancellation. |

The host supplies model generation and the initial granted tool list. Agent
runtime capabilities named `agent.run` are excluded from that list to prevent
recursive runtime dispatch; the worker cannot discover or invoke any other
capability. Child invocation dispatch uses eight workers, a queue of 32
requests, and a limit of four outstanding requests per initiating app. Queue or
quota saturation fails visibly and creates no additional OS thread.

Chat can select a supported engine per thread and pins the engine receipt for
that send. If a selected engine or exact contract match is unavailable later,
Chat falls back to its plain grant-aware path and records the fallback reason.

## Lifecycle and cancellation

The ready deadline is 10 seconds, the idle deadline is 120 seconds, stdout
lines are capped at 2 MiB, with up to four queued events. A full queue
backpressures the worker. Requests are capped at 16 MiB before the newline;
writes time out after at most two seconds. Captured stderr is capped at
16 KiB and omitted from exit diagnostics. On teardown the host terminates
the worker's Unix process group or Windows job. A callback
and the answer to it reset the idle deadline.

A native action may wait about five minutes for your answer, within the total
duration. Any other tool or model call that nobody approves within 125 seconds
arrives as refused. In both cases, approving the prompt later starts nothing,
and the same happens at once when the job is cancelled while a prompt is open.
Inside a routine, a request that needs approval can stay unanswered for hours
while the owner decides. That time counts toward neither the idle deadline nor
`max_duration_secs`, so a worker must not apply a short timeout of its own. A
denied or expired request arrives as a `refused` tool result or a rejected action.

Cancellation sends `cancel`, waits one second, and
then terminates the process if needed. Shutdown has a two-second deadline.
Late output cannot commit after cancellation because kernel finalization
revalidates the Run, grant, app identity, and deadline.

This host accepts protocol versions 1 and 2. A worker must speak exactly the
version its package declares, and a version 1 worker cannot use version 2
messages. Changes to this shape require a new protocol version; there is no
permissive fallback. An addition that a worker must request in its `ready`
event, like `tool_contracts` and
`images`, keeps its version.
