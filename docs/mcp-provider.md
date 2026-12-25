---
title: Serving capabilities over MCP
layout: default
parent: Extending Kestral
nav_order: 3
---

# Serving selected capabilities over MCP
{: .no_toc }

1. TOC
{:toc}

## Model

Outbound access is disabled by default. An MCP export profile names exact
capabilities and materializes as a zero-capability `mcp-export/<profile-id>`
virtual app with ordinary exact grants. `tools/list` is derived from that
principal's currently live grants. Each `tools/call` creates an attributable
Run under that principal before using the normal kernel action path. Remote
clients never choose app IDs, grant IDs, or capability references.

## Create an export

1. Open **Settings → Advanced → Share actions over MCP**.
2. Choose **Create export profile** and enter an ID and display name.
3. Select exact installed capabilities. Provider-wide export is not available,
   and a profile needs at least one.
4. Choose the call policy. Keep **Require local approval** unless unattended
   access is intentional.
5. Leave full results and artifact references disabled unless the client needs
   them; either may disclose local data.
6. Save the profile and choose **Generate credential** on its card. Store the
   bearer token immediately, with **Copy** if you like. It is shown once.
7. Enable the profile, then start the gateway.

The gateway serves Streamable HTTP at `/mcp`, bound to `127.0.0.1:8137` by
default. Enabled profiles with a credential become independent virtual
principals. Rotate or revoke a credential without changing other profiles.

Each card lists the actions it shares. **Edit** opens the saved values; disable
an enabled profile before changing it. A profile without a credential shows
**No credential** and accepts no requests.

### What can be shared

A remote principal cannot name a file, folder, conversation, artifact or model
profile for its permission, and nothing fills in input that Kestral itself
supplies. Actions that need either are not listed and are not served: Chat, the
file broker, the artifact library, model providers, permission tools, identity
actions, agent engines, app memory, app data exports and proposals, and actions
that take a file from an app's own page. A
profile saved by an earlier version keeps such an entry until you clear it, but
remote clients do not see it.

## Security and audit

The gateway validates origins, limits request bodies, sessions, rates, and
invocation time, and writes `mcp-gateway-audit.jsonl`. An unavailable audit sink
prevents startup or tool execution. The UI shows recent in-memory activity for
the current session, with the profile, the action and, for a call that did not
succeed, the reason; the JSONL file is the durable audit source.

If the host cannot record authorization, the gateway returns an error before
running the tool. Error `-32004` means the tool already ran but the host
could not finish recording the call. Verify the effect before retrying,
especially for writes.

`requires-approval` exports prompt through local trusted chrome for every call.
MCP read/write annotations remain advisory; grants are authoritative. OAuth 2.1
protected-resource metadata is disabled in the 0.1 series because resource and audience
validation are not implemented. Bearer tokens authenticate an owner but do not
provide transport encryption.

## Remote transport

A Cloudflare Tunnel may forward a public hostname to the loopback listener, but
it is transport only, not authentication:

```yaml
ingress:
  - hostname: mcp.example.com
    service: http://127.0.0.1:8137
  - service: http_status:404
```

Use a TLS-protected private tunnel or reverse proxy, retain bearer
authentication, and restrict the exact client origin where applicable. Do not
expose the loopback gateway directly by changing its bind address.
