---
title: Managing apps
layout: default
parent: Using Kestral
nav_order: 1
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Managing apps
{: .no_toc }

1. TOC
{:toc}

Apps are how a Kestral workspace grows around its owner. A package can add a
focused standalone surface, contextual integration, capabilities for granted
callers, or a combination of them without adding task-specific behavior to the
host. Bundled and third-party apps use the same capability authority model.

## Supported install sources

Kestral 0.1 installs app packages from:

- a local package directory; or
- a public HTTPS Git repository; or
- one folder of such a repository.

The selected folder or repository may contain `app.json` at its root or under
`dist/`. For an app in a folder of a larger repository, open that folder in the
browser and use its address, for example
`https://github.com/ManuelZierl/kestral/tree/main/apps/chat-export`. The part
after `tree` is the branch or tag; its name cannot contain a slash. `.ahpkg` archives and private Git authentication are not supported in
the 0.1 series.

## Review and install

1. Open **Apps → Install an app**.
2. Select **Folder on the Kestral host** or **Public Git URL** and enter the
   source. A folder is a path on the computer that runs Kestral.
3. Choose **Review app**. Kestral parses declarations, verifies checksums and an
   optional publisher signature, and stages immutable bytes. It does not load
   app UI or run backend code.
4. Start with the decision summary: publisher trust, how the app runs, and every
   requested permission. Data retention, features, setup, schemas, and package
   internals remain available in collapsed disclosures.
5. If a valid signature uses an unknown key, compare the shown key ID with the
   publisher's through a trusted channel before choosing **Trust key**. Trust is scoped to that app identity.
6. Choose **Install app** to continue. A fresh install does not repeat the same
   declarations in a second diff. Trusted chrome shows one checklist before the
   app is installed: the app's own permissions, and as **Let Chat use …** what
   other apps such as Chat may do with it. You choose each one separately. If the
   installation fails, none of them is granted. The outcome appears below the buttons, with technical
   details of a failure under **Details**.

Reviewing exactly the installed files says **This version is already
installed**. If data of an earlier install was kept, the review says that it
will be used again.

Unsigned packages are visibly marked but may be installed. Invalid or revoked
signatures are rejected.

The reviewed bytes, not the source path, are installed. Kestral copies the
staged package into its content-addressed app store and retains the package
digest alongside the separately sealed kernel manifest. Backend code is not run
during review. A denied permission produces no grant; installation may continue
with the approved subset.

The install record retains app/version identity, package and manifest digests,
install time, host-version floor, active state, and verified code revisions. It
does not persist the approved permission subset separately. Declared secret
names appear during review, but values are entered later through the app's
host-owned settings under **Settings → Apps**; secret values are never part of a
package or install record. Uninstalling keeps them unless you choose **Also
delete stored secrets**. A kept secret is available again to an app you install
later under the same ID.

For `data.kind = "host-managed"`, review explains direct owning-screen access,
delegated grants and Runs, retention, reinstall, and explicit purge behavior.
Technical details list every collection and its record schema, enabled operation,
index and uniqueness rule, record/query quota, and total byte ceiling. These apps
have no backend process. Any exported read action is a fixed host operation, not
publisher code, and still requires grants from delegated callers.

{: .warning }
An `mcp-stdio`, executable, or agent-worker backend marked **unsandboxed** runs
as the backend operating-system account. Kernel grants control calls routed
through Kestral; they do not prevent that process from directly reading files or
using the network. Kestral repeats this warning prominently, outside collapsed
technical details, in every install, update, downgrade, and revert review whose
target package is unsandboxed. The existing operation confirmation remains the
per-operation decision; Kestral does not add a habituating second checkbox.
Install native backends only from publishers you trust.
Release builds require an explicit unsafe-native-backend opt-in before such a
package can activate.
The per-user, non-administrator procedure and its broad security effect are
documented under [Agent Engine opt-in]({{ internal_link_prefix }}{% link getting-started.md %}#agent-engine-opt-in).

Backends marked **sandboxed**, agent workers included, run in the operating
system's sandbox: Bubblewrap at `/usr/bin/bwrap` on Linux x86-64 and ARM64,
AppContainer on Windows, and `sandbox-exec` on macOS. They reach their package,
their own app data, and system runtime files, but not your other files or the
network. Kestral refuses activation visibly if the sandbox is unavailable. The
unsafe-backend opt-in does not override this refusal. See
[Backend sandbox]({{ internal_link_prefix }}{% link trust-model.md %}#backend-sandbox).

Ubuntu 24.04 and later restrict unprivileged user namespaces through AppArmor
(`kernel.apparmor_restrict_unprivileged_userns=1`), so the refusal names that
restriction until an administrator loads an AppArmor profile that grants
`userns` to `/usr/bin/bwrap`. Such a profile lets every local user create user
namespaces through Bubblewrap, which is the attack surface the Ubuntu default
restricts; weigh that before enabling it.

## Updates, downgrades, and revisions

Inspecting another package with the same app ID starts a managed transition.
Kestral shows capability, permission, surface, backend, and version changes
before applying it. The review also shows any app-data format change and marks a
publisher-declared destructive migration. Higher versions are updates. Lower
versions require explicit acknowledgement and are refused when current data
would require an undeclared reverse migration. A package with the installed
version number but different files is refused: a changed app needs a new version
number. Uninstall the app first to install such files anyway.

Prior code revisions are retained for an explicit revert. The card lists them
under **Versions kept**, marks the installed one and offers **Review revert to**
for the others. A version whose update failed is not kept in that list. A transition is
journaled so startup can complete or roll it back after interruption. For a
declared data-format change, Kestral migrates a staged copy, validates it with
the target backend, retains the source as a recoverable backup, and then changes
the active pointer. Failed activation restores the old data and code. Configure
the retained backup count under **Settings → Kestral profiles**; it can never be
lower than one.

Host-managed updates do not run publisher migration code. Transition planning
validates all retained records and quotas against the target declaration before
the approval can be applied, including while the app is disabled. Compatible
changes are accepted and preserve a pre-change contract snapshot before the
first later write; incompatible changes refuse without replacing data or code.

The kernel registry has no in-place upgrade operation. The host therefore
performs update, downgrade, and revert as one serialized uninstall/install
transition. Uninstall tears down the old identity and authority before the new
sealed manifest is installed. The current candidate asks for the target
revision's full requested grant set again; only grants approved in that new
review are issued. Kestral stores no separate approved subset. Prior denials and
revocations therefore cannot become silent grants, while unchanged requests are
still shown again. Removed capabilities lose their grants.

## App status

**Apps** lists **Your apps** first; the apps that ship with Kestral are under
**Bundled with Kestral**, collapsed. Each card shows one of three states:

| Status | Meaning |
|---|---|
| **Active** | The app is running. Permissions you have not granted are counted on the card; actions that need them are refused. **Review permissions** opens them. |
| **Disabled** | You switched the app off. |
| **Failed to start** | The app is installed but its backend did not start. The card gives the reason and **Retry**, which starts the same inspected version again. Granted permissions stay, and it does not ask again for one you refused or revoked. |

An **Unsandboxed** badge stays on an app whose native code runs with the full
access of your user account, including a tool server you connected without
isolation. An app's own screen says when Kestral refused one of its actions for
lack of a permission and offers to ask for it through trusted chrome.

## Disable, enable, and uninstall

- **Disable** stops the backend, removes the app from the active kernel, closes
  its surfaces, and revokes related grants while retaining its installed bytes
  and host-owned configuration.
- **Enable** reinstalls the retained, verified revision and asks the owner to
  review its requested grants again.
- **Uninstall** removes retained app code. The confirmation lets you purge app
  settings, credentials, and app data explicitly.

Host-managed records follow the same keep/purge choice. Reinstalling the same
app ID may reuse retained records only when the active package declaration can
validate them; app identity alone never reinterprets or deletes retained data.

Runs and artifacts remain after uninstall because they are trusted audit and
provenance records. Bundled components are read-only and cannot be managed from
this lifecycle UI.
