---
title: Extending Kestral
layout: default
nav_order: 4
has_children: true
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Extending Kestral

Kestral's developer platform exists to support the personal workspace: a user
should be able to turn a recurring need into a focused app without forking the
host or rebuilding model, credential, permission, and lifecycle infrastructure.
Standalone surfaces provide task-specific interaction, extension contributions
add contextual UI, and capabilities plus artifacts provide grant-mediated
composition.

Kestral supports two extension paths in the 0.1 series:

| Path | Best for | What the host derives or loads |
|---|---|---|
| [App package]({{ internal_link_prefix }}{% link writing-apps.md %}) | A named, versioned product with declared permissions, optional custom UI, configuration, artifacts, and managed lifecycle | `app.json`, checksummed UI/backend payload, kernel manifest, handlers, and surfaces |
| [Bare MCP server]({{ internal_link_prefix }}{% link tool-servers.md %}) | Making existing tools usable quickly, without a Kestral package | Generic app identity, form surfaces, result artifacts, and approval-required grants from MCP tool schemas |

For a new purpose-built experience, start with the repository's working,
dependency-free scaffold rather than an empty manifest:

```bash
node scripts/create-app.mjs ../my-focus-app \
  --id com.example.my-focus-app \
  --name "My Focus App"
```

It produces an installable custom dashboard with host-managed data, integrity
hashes, and one narrow model action whose result remains reviewable before it
changes app state. [Writing app packages]({{ internal_link_prefix }}{% link writing-apps.md %})
explains how to turn that starter into a specific product.

For a backend-driven example, see the
[Hindsight Memory example]({{ internal_link_prefix }}{% link hindsight-memory.md %}). It pairs an
MCP stdio backend with a dashboard, a Chat conversation strip, Chat tools bound
to the current conversation, and a versioned app-data file.

Kestral can also act as an MCP provider. See
[Serving capabilities over MCP]({{ internal_link_prefix }}{% link mcp-provider.md %}) when a remote MCP
client should call a narrow set of capabilities already installed in Kestral.

All paths preserve the same mediated boundary: an extension declares behavior,
but the host controls installation, grants, trusted chrome, capability
invocation, and provenance. Unsandboxed native code can still act directly with
the backend operating-system account's authority. MCP remains an adapter
protocol and does not enter the kernel's domain model.
