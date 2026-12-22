# Action Scripts

**Status: experimental example app for [issue #16](https://github.com/ManuelZierl/kestral/issues/16).**
It runs a short script that calls tools of your other apps. The script is
checked as a whole before its first call, each call is an ordinary Kestral
action under this app's own permissions, and progress is saved after each step.

```rhai
let person = contacts.lookup("Anna");
let receipt = payments.send(person.iban, 10, "EUR", #{note: "Lunch"});
return receipt;
```

The app is an ordinary [agent worker](../../docs/agent-workers.md) package.
Nothing about scripts is in the kernel or the host. The engine is Rust, compiled
to a WebAssembly module that imports nothing: no clock, file, network or
environment. [Rhai](https://rhai.rs) is only its parser, and no Rhai code is
evaluated. `app/worker.mjs` carries protocol lines between Kestral and the
module.

## Decision

DECISION

## Build and install

You need Rust with the `wasm32-unknown-unknown` target and Node.js 22 or newer.

```sh
rustup target add wasm32-unknown-unknown
node examples/action-script/build.mjs
```

This writes `examples/action-script/dist`, about 0.5 MiB. The same package runs
on every platform that Kestral supports: it contains no native binary, and
Kestral brings the Node.js runtime. `app.json` pins the SHA-256 of each file.
The package is unsigned, and two builds may differ, because the module contains
paths of the machine that built it.

1. Install it under **Apps → Install an app**. A release build needs the opt-in
   for unsandboxed native backends, because agent workers have no operating
   system sandbox yet. The WebAssembly module cannot reach your system, but the
   Node.js process around it could, so the warning applies.
2. Under **Settings → Permissions**, give **Action Scripts** each tool that a
   script may use. Choose **Requires approval** for everything that can change
   or send something.
3. Open **Action Scripts**. Write a script, or describe the goal and let your
   local model write one. **Check script** runs nothing.

## The language

A script is a list of statements that ends with `return`:

- `let name = value;`, a tool call, or `return value;`
- A value is a string, number, `true`, `false`, `()` (null), an earlier name, a
  field of an earlier result, or a tool call.
- `app.action(a, b)` gives the required parameters in the order in which the
  tool lists them. A final `#{name: value}` sets optional ones.

There is no arithmetic, condition, loop, function, list, or string building.
These are errors when the script is checked, like unknown tools, wrong types,
and fields that a tool does not promise to return. Kestral validates the values
of every call again.

The names come from the tools that this app has permission for. `mcp-people`
becomes `mcp_people`. **Tools a script can use** lists them, and says why any
other tool cannot be used.

| Limit | Value |
| --- | --- |
| Script | 8 KiB, 256 syntax nodes, 16 calls |
| Values of a call that asks you | 4 KiB, the most an approval shows in full |
| One result, all results | 32 KiB, 64 KiB |
| WebAssembly memory | 128 MiB |
| One call, including your answer | 120 seconds |

## What is checked

Before the first call, and again before every later one:

- **A tool that is not declared read-only needs a "Requires approval"
  permission.** MCP tools never count as read-only, whatever they claim. The
  approval is Kestral's own prompt and shows the values that will be used, not
  the script.
- **Data stays with its app unless you agree.** Every result carries the names
  of all apps whose data went into it, also through several calls. Passing it to
  another app needs a tool that asks. The exception is a read-only tool of an
  app that you list under **Local apps** in this app's settings.

A script cannot branch, so data can influence only the values it is written
into, and a tool's output can never add a step. The model that writes a script
sees your request and the list of tools, never a tool's output. What a tool does
with its input is beyond these checks, and a wrong but valid script is still
wrong: read it, and read the approvals.

## Stopping and continuing

Each step is its own Kestral action. The app saves the ID of a try before it
requests the step, and clears it together with the answer. So after a restart
of the app or of Kestral:

- Finished steps are not run again. Their results are part of the saved run.
- A step that you denied, or did not answer in time, did not run. You can run it
  again.
- A step that failed, or whose answer is missing, may have taken effect. The app
  first looks for the answer in its own transcripts. Otherwise it says so and
  waits. Only you can run that step again, and you are asked for approval again.
- Nothing continues by itself.

**Stop** also ends a step that waits for your approval, and approving it later
starts nothing. The app then still treats that step as one without an answer.
To skip a step, deny it instead. Tool servers are not reconnected after a
restart of Kestral: connect them, then open the app again.

If a tool has a text parameter named `idempotency_key`, the app fills it with an
ID that is the same for every try of that step, so the tool can recognize a
repetition. The app cannot undo a step.

A saved run is refused if the script or the declaration of one of its tools
changed since.

The engine can also run a whole script in one action, with the job
`{"job": "run", "key": "...", "source": "..."}` as the only user message of
`agent.run`. That is for callers that keep no state, such as a routine. The
tools then run under the permissions of the app that calls it. Inside a routine,
each step that needs approval waits in the routine approval inbox, for as long
as the routine allows. If Kestral restarts meanwhile, the script ends there:
only the waiting step can still be approved, and the steps after it do not run.

## Tests

```sh
cargo test --manifest-path examples/action-script/Cargo.toml
node --test examples/action-script/test/package.test.mjs examples/action-script/test/runs.test.mjs
cargo test -p host --all-features --lib action_script -- --ignored
```

The first runs the engine against the real kernel with stand-in tools. The
second runs the built package's worker process and stops the app at every point
of a step. The third installs the package in a real host with Kestral's approval
prompts and an MCP server process, and covers denial, cancellation, a late
approval, a server that dies during a call, a restart of the host, and a routine
whose steps wait for approval. The last two need the built package.
