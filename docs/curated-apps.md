---
title: Curated apps
layout: default
parent: Using Kestral
nav_order: 2
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Curated apps
{: .no_toc }

1. TOC
{:toc}

This list is an optional discovery aid for focused independent apps, not a
host-controlled marketplace. Curated apps are useful starting points for
growing a personal workspace beyond Chat. None of them is bundled with Kestral.

The apps below are written by the Kestral maintainer and live in the
[`apps/`](https://github.com/ManuelZierl/kestral/tree/main/apps) folder of the
Kestral repository. That folder gives them no special rights: they are reviewed,
installed and granted permissions like any other app. Apps by other authors stay
in their authors' own repositories.

{: .warning }
Curated does not mean sandboxed, security-audited, or endorsed without
reservation. Always review the package identity, publisher, backend authority,
and every requested permission before installing. A native backend can exercise
the full authority of your operating-system account outside Kestral's grants.

## App list

| App | Focus | Address for **Public Git URL** |
|---|---|---|
| Chat Export | Download the current Chat conversation as Markdown, text, JSON, or safe HTML. | [apps/chat-export](https://github.com/ManuelZierl/kestral/tree/main/apps/chat-export) |
| Kestral Pi (installed as **Agent Engine (pi)**) | Add an optional agent engine that routes model and tool calls through Kestral. Its native backend requires explicit unsafe-backend opt-in. | [apps/pi](https://github.com/ManuelZierl/kestral/tree/main/apps/pi) |
| Excalidraw (installed as **Whiteboard**) | Keep multiple local canvases in Kestral-managed app data and review proposed canvas operations. | [apps/excalidraw](https://github.com/ManuelZierl/kestral/tree/main/apps/excalidraw) |
| Model Profiles | Save reusable model, prompt, generation, and tool configurations for Chat. | [apps/model-profiles](https://github.com/ManuelZierl/kestral/tree/main/apps/model-profiles) |
| Goal Chat | Work toward a goal while keeping the current solution, decisions, constraints, questions, and assumptions explicit. | [apps/goal-chat](https://github.com/ManuelZierl/kestral/tree/main/apps/goal-chat) |
| Daily Review | Keep daily notes and nested tasks, with optional AI suggestions to review. | [apps/daily-review](https://github.com/ManuelZierl/kestral/tree/main/apps/daily-review) |
| Web Search | Answer questions from the web with sources: Wikipedia, Stack Overflow, your own SearXNG instance or Brave Search, and pages or PDFs you name. | [apps/web-search](https://github.com/ManuelZierl/kestral/tree/main/apps/web-search) |
| Analysis | Calculate with files attached to a chat and create charts, spreadsheets, PDF documents and archives. | [apps/analysis](https://github.com/ManuelZierl/kestral/tree/main/apps/analysis) |
| Images | Create and change pictures with an image server you run or choose. | [apps/images](https://github.com/ManuelZierl/kestral/tree/main/apps/images) |
| Local Dictation | Turn recordings from Chat into text with a speech server on the same host. | [apps/dictation](https://github.com/ManuelZierl/kestral/tree/main/apps/dictation) |
| Read Aloud | Listen to replies in Chat through a speech server you run or choose. | [apps/read-aloud](https://github.com/ManuelZierl/kestral/tree/main/apps/read-aloud) |
| Push Notifications | Hear how routines went while Kestral is closed, in browsers, phones, the ntfy app or through a webhook. | [apps/notifications](https://github.com/ManuelZierl/kestral/tree/main/apps/notifications) |
| Scoped Memory | Recall artifact copies that you approved one by one. | [apps/scoped-memory](https://github.com/ManuelZierl/kestral/tree/main/apps/scoped-memory) |
| Hindsight Memory | Durable memory for Chat through a [Hindsight](https://github.com/hindsightai/hindsight) server you run. | [apps/hindsight-memory](https://github.com/ManuelZierl/kestral/tree/main/apps/hindsight-memory) |

Two more apps have to be built on the Kestral host first, because their package
contains local paths: [Documents](https://github.com/ManuelZierl/kestral/tree/main/apps/documents)
(see [Search local documents]({{ internal_link_prefix }}{% link user-guide.md %}#search-local-documents)) and
[Antigravity](https://github.com/ManuelZierl/kestral/tree/main/apps/antigravity)
(see [Agent workers]({{ internal_link_prefix }}{% link agent-workers.md %})).

The first five apps were tested for `v0.1.0-alpha.2`. The
alpha compatibility record applies only to the exact source commits and package
digests retained with the release. Compatibility evidence proves the recorded
package and lifecycle checks; it is not a security endorsement or a promise
about later versions.

## Install a curated app

1. Obtain an app from its publisher and install its declared runtime
   requirements. Public Git installation also requires `git` on the machine
   running the Kestral host.
2. Open **Apps → Install an app** and select **Public Git URL**.
3. Paste the address from the list, or the repository URL supplied by the
   publisher.
4. Choose **Review app**. Check publisher trust, how the app runs, and its
   requested permissions first. Open the technical details when you need the
   app ID, package contents, or compatibility information.
5. Continue only with the permissions you intend to grant.

Kestral installs the reviewed package bytes from `app.json` or `dist/app.json`;
it does not run a repository's build during installation. See
[Managing apps]({{ internal_link_prefix }}{% link managing-apps.md %}) for the complete review, update,
disable, and uninstall workflow.

## Curation criteria

An app proposed for this list should:

- have a public HTTPS Git repository, or a folder in one, with an installable
  `app.json` or `dist/app.json` and a clear open-source license;
- declare a stable app ID, version, supported Kestral version, maintainer, and
  runtime requirements;
- explain its purpose, data storage, deletion behavior, requested permissions,
  and any unsandboxed native authority;
- request only the authority needed for its documented behavior;
- provide source, build instructions, tests, and committed package output that
  can be compared with a clean build;
- pass Kestral package inspection and work on a currently supported Kestral
  release; and
- have no unresolved critical security issue known to the Kestral maintainers.

Curation is intentionally revocable. A listing may be changed or removed when
an app becomes incompatible, unmaintained, misleading, or unsafe.

## Propose an app

Open a [Kestral issue](https://github.com/ManuelZierl/kestral/issues/new) titled
`Curated app proposal: <app name>` and include:

- the app name, repository URL, app ID, current version, license, and
  maintainer;
- a short description of the user problem it solves;
- the minimum Kestral version and supported operating systems;
- screenshots or a short demonstration of its primary workflow;
- backend kind, authority mode, runtime dependencies, data locations, and
  network behavior;
- every requested permission and why it is necessary;
- exact build and test commands, plus how committed package output is produced;
  and
- known limitations, security considerations, and maintenance expectations.

A maintainer will review the proposal against the criteria above and may ask
for package, documentation, permission, or test changes. Once accepted, add the
app to this page in a pull request. Listing decisions concern this curated page
only; they do not grant an app special host authority or bypass normal package
review.
