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

The package backend declares `kind: "agent-worker"`, `protocol_version: 1`, and
a checksum-pinned worker entry. Its manifest must declare exactly one
`agent.run` capability and an `agent-transcript` artifact type. It has no need
for self-grants: authority comes from the app that invokes `agent.run`.

The host starts one worker process per `agent.run` invocation. Messages are
newline-delimited JSON on standard input and output. Unknown fields, malformed
JSON, an unexpected message order, or a protocol mismatch fail the invocation.
The worker must emit this first:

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
delegates a task to the official CLI using
[Google's ACP interface](https://antigravity.google/docs/ide/extensions/acp/).
It is an external agent. The Google AI connector remains a separately
billed Gemini API-key profile. Kestral has no confirmed participating-app
entitlement for direct Google AI Ultra inference.

1. On the host, install the official CLI, verify `agy --version` and run
   `agy acp --login` interactively using an eligible personal account.
   Check `/usage`, `/config` and the active model in `agy`. Disable credit
   overages and paid provider overrides if you require plan-only usage.
   [Google's plans](https://antigravity.google/docs/plans/) govern quota,
   model availability and any overages.
2. From `apps/antigravity` run `node build.mjs /absolute/path/to/agy`
   using Node.js 22+. On Windows use the absolute path to the executable.
   Inspect the generated `dist` package. It pins the path, not the CLI bytes.
3. Use **Apps → Install an app** with that directory. The unsigned
   package requires the unsafe native backend opt-in. Keep Chat's
   `agent.run` grant approval-required. Select **Antigravity (external CLI)**
   in **Agent engine**. Do not select this cloud agent for local-only work.
4. For manual verification, start a fresh test thread, submit a simple
   question and review the outgoing context before approval. Confirm the
   reply, transcript and Run. Cancel a second task and inspect `/usage`.
   Disable the app to disconnect Kestral; manage logout and reconnect in
   the CLI. This example has automated protocol tests but has not been
   qualified against a live eligible account.

Each invocation sends thread text and system instructions to a new
`agy acp --process-per-session --sandbox` session in an empty temporary
directory. It reports progress, declines ACP permission requests, supplies
no Kestral tools or API keys, and stops on authentication, quota or task
failure. The CLI selects its own model. CLI settings, globally allowed tools,
hooks, account storage and retained sessions remain outside Kestral grants.
The terminal sandbox is not process isolation. Kestral cannot verify the
CLI's active billing source or manage its account, quotas or models.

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

Outside a routine, a tool or model call that nobody approves within 125 seconds
arrives as refused, and approving its prompt later starts nothing. The same
happens at once when the job is cancelled while a prompt is open. Inside a
routine, a `tool-request` that needs approval can stay unanswered for hours
while the owner decides. That time counts toward neither the idle deadline nor
`max_duration_secs`, so a worker must not apply a short timeout of its own. A
denied or expired request arrives as a `refused` tool result.

Cancellation sends `cancel`, waits one second, and
then terminates the process if needed. Shutdown has a two-second deadline.
Late output cannot commit after cancellation because kernel finalization
revalidates the Run, grant, app identity, and deadline.

Protocol version 1 ships with the host adapter contract. Host and worker changes
that alter this shape require a coordinated protocol-version release; there is
no permissive fallback. An addition that a worker must request in its `ready`
event, like `tool_contracts` and `images`, keeps version 1.
