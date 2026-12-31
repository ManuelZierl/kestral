---
title: Tool servers
layout: default
parent: Using Kestral
nav_order: 3
---

{% assign internal_link_prefix = "" %}{% assign jekyll_major = jekyll.version | split: "." | first %}{% if jekyll_major == "3" %}{% assign internal_link_prefix = site.baseurl %}{% endif %}

# Connecting MCP tool servers
{: .no_toc }

1. TOC
{:toc}

Kestral can consume MCP servers over a local stdio process or MCP Streamable
HTTP. A saved server is normally only configuration: Kestral does not connect,
install, or grant it until you choose **Connect**.

A newly created profile includes one saved shortcut named **Kestral
documentation**, an unauthenticated GitMCP endpoint for the public Kestral
repository. It follows the same rule: startup makes no network request and does
not discover tools, install an app, or request a grant. Review the URL and choose
**Connect** only when you want to use it. The entry is an ordinary MCP server,
so you can edit or delete it without contacting the endpoint.

The current adapter requests MCP revision `2025-06-18` and also accepts a server
negotiating the earlier `2025-03-26` revision. Initialization must include server
identity, version, capabilities, and the tools capability. Every advertised tool
must provide an object-root `inputSchema`; an advertised `outputSchema`, available
from newer servers, must also have an object root. Malformed servers and revisions
outside this supported set fail the connection.

One HTTP, SSE, or stdio JSON-RPC message from a server is limited to 8 MiB; a
message Kestral sends to a stdio server is limited to 12 MiB. One complete
paginated tool discovery is limited to 16 MiB and 10,000 tools. Invalid cursors,
incomplete JSON-RPC responses, and results without a valid MCP content array fail
closed. Text-only results remain convenient JSON or text values; structured
content stays structured, and non-text content is retained as MCP content items
rather than reported as an empty success.

## Add and connect a server

1. Open **Settings → Tool servers**.
2. Choose **Add tool server**.
3. Enter a stable ID and display name.
4. Choose **Local command (stdio)** and enter the executable under **Command**
   plus one argument per line under **Arguments**, or choose **Remote endpoint
   (HTTP)** and enter its MCP URL. Spaces within one argument are preserved.
5. For an HTTP server, choose **None**, **Sign in with your account**, **Bearer
   token**, or **Custom secret header** under **HTTP authentication**. Save the
   server first. Then sign in, or enter the credential in the OS-backed field
   shown on its row.
6. Choose **Connect**.
7. Review the tools discovered during the MCP handshake and answer the
   trusted-chrome permission requests.

**Cancel** stops a connection that is still starting. While a server is
connecting or disconnecting, wait before editing its
configuration, deleting it or changing its credentials. Disconnect a live
server first. If a connection request is interrupted, refresh its status
before retrying: installation may already have completed.

Disconnecting a server, or restarting Kestral, removes its app and every
permission over it. Kestral remembers which other apps had access and offers it
again in trusted chrome the next time you connect. Restored access asks for your
approval on each use, even if it was **Don't ask** before, and a permission with an end
date keeps that date. Refusing clears the offer. Changing the server's command,
arguments, address or authentication type, or deleting it, discards it.

A connected server's row shows how many of its tools are allowed, with **Review
permissions** when some are not.

## When a local command does not connect

A command that cannot be found is reported as such. Otherwise the row shows why
the launch failed and the server's last lines of error output.

On Linux an isolated server has no network and sees only the system program
directories and the files named by absolute path in its command and arguments. A
program installed elsewhere, such as under a version manager, needs its full
path under **Command**. When isolation is unavailable, cannot run the command, or
the isolated server fails, the row also offers **Connect without isolation**.
**Retry connection** always stays isolated.

After connection, the server appears as an app. Its tools receive generic form
surfaces and result artifacts derived from their JSON Schemas. Each form is
headed by the tool's title, or its name written as words, and field labels and
help come from the schema. Results that list titles with web addresses are
shown as links, text results as text, and the full result stays under
**Returned result**. Simple scalar properties receive individual controls. Arrays, nested objects, unions, and
other structured inputs use an explicitly labelled JSON-object editor with the
advertised schema available alongside it; Kestral never flattens those values
into misleading text fields. Calls require approval by default. Because bare
MCP metadata does not reliably describe side effects, generated capabilities
are `unspecified`; submitting their own generic forms therefore still opens
trusted chrome under that default policy. A packaged app can provide a custom
surface when the tool needs a guided end-user workflow.

Bearer authentication sends `Authorization: Bearer <credential>` on every MCP
HTTP request. Custom secret-header authentication accepts an HTTP header name
and an optional non-secret value prefix; the credential itself never enters
host config or frontend state. A prefix that is a plain word,
such as `Token`, is saved with the space that separates it from the credential,
and the form shows the header as it will be sent. For example, X's app-only endpoint at
`https://api.x.com/mcp` uses the **Bearer token** option. Authentication failures
remain attached to that server row with **Retry connection**, so a final status
refresh does not erase the failure.

Static headers do not cover mTLS, cookies, or request-signing schemes. Servers
requiring those need a compatible local bridge.

## Sign in with your account

Many hosted servers want you to sign in at their provider instead of giving you
a token. Choose **Sign in with your account** under **HTTP authentication** and
save.

1. Choose **Sign in** on the server's row. Kestral asks the server where to sign
   in. Nothing opens yet.
2. Check the address and the access it asks for, then choose **Open sign-in
   page**. Sign in there and allow the access. The provider's page is a normal
   page in your browser; Kestral never sees your password.
3. The browser returns to a short page of Kestral. Close it. The row now says
   **Signed in at** and lists the access.
4. Choose **Connect** and decide about the tools as with any other server.

Signing in allows no tool by itself, and allowing a tool never signs you in.
**Cancel sign-in** makes an open page useless, and a page is only good for ten
minutes.

Kestral renews the sign-in by itself while the provider permits it. When it has
ended or was withdrawn, tools fail with a request to sign in again, and the row
says so. When a tool needs more access than you gave, the row names it, and
**Sign in again** asks the provider for it. You can do both while the server is
connected, and its permissions stay as they are. If you sign in as someone else,
the same tools act as that person from then on.

**Sign out** deletes the sign-in from this computer and asks the provider to end
it. The row tells you when the provider did not confirm that; remove Kestral
from your account there in that case. Deleting the server or changing its
address, or its kind of authentication, does the same without waiting for an
answer.

Some providers do not accept new programs by themselves. Register Kestral there
with the return address shown in the form, enter the **Client ID** you get, save,
and, if there is one, add the client secret on the row. In the desktop app the
return address is `http://127.0.0.1:41739/callback`. In a browser it is
`/api/mcp-oauth/callback` below the address you open Kestral at.

This follows the authorization part of the MCP specification of 2025-11-25:
protected resource metadata, OAuth or OpenID Connect server metadata, dynamic
client registration, PKCE with S256, resource indicators, refresh, and
revocation. Not supported:

- servers that do not publish protected resource metadata, as older ones do;
- providers without PKCE S256;
- Client ID Metadata Documents, which need an address on the web for the
  program itself;
- client credentials, signed client assertions, and mTLS;
- a choice between several sign-in providers: Kestral uses the first one the
  server names.

## Request access from Chat

Chat does not automatically receive every connected server tool. When a user
asks what MCP access is available, Chat can call the bundled **Permissions**
app's general read-only requestable-permission tool. It returns exact ungranted
capabilities from every installed provider, including currently connected MCP
providers, with bounded descriptions and effects. If no MCP entries appear,
connect a server first; an entirely empty result means no installed capability
is currently requestable.

After selecting an exact entry, Chat can create a proposal for that capability.
The proposal is a provenance-stamped artifact, not a grant, and changes no
authority by itself. The host constrains the proposal tool to the same bounded
general candidate set and does not supply it when the set is empty. Kestral does
not expose the MCP tools themselves as callable until their grants exist.

Review the proposal card in Chat and choose **Review and grant**. Kestral
revalidates the connected provider and capability, then shows the exact grant in
trusted chrome. Approval gives the requesting app access to that capability
with **Ask me every time** as the default policy, so the
later tool call still requires its own decision.

The saved Kestral documentation shortcut follows this same flow. Connecting it
does not automatically give Chat access or open a second grant prompt. Request
only the exact documentation tools you want through the proposal and
trusted-chrome review above.

If another active permission already covers the capability with **Tell me** or
**Don't ask**, the card reports that effective policy instead of claiming that every
call will ask. Use **Settings → Permissions** to change or revoke it.

This is the deliberately plain compatibility floor: a server author does not
need to know Kestral or write a manifest. A packaged app can progressively add
stable identity, custom surfaces, richer artifact types, agents, skills,
automations, configuration, and explicit integration grants without changing
the kernel model.

MCP tool results remain durable in **Artifacts**. Chat hides their inline cards
by default; enable **Settings → Chat → Conversation details → Show activity
details** to show compact result cards. **Open in Artifacts** opens, focuses, and
briefly highlights the complete result.

## Disconnect or change a server

Choose **Disconnect** on the generated app under **Apps**, or beside the server
under **Settings → Tool servers**, before editing or deleting configuration.
Disconnecting uninstalls the bridged app, revokes its grants, and shuts down the
transport.
The saved server can be connected again later, but Kestral does not reconnect
it on later startups. The seeded Kestral documentation shortcut follows the
same rule: every connection begins with an explicit **Connect** action.

Changing an authenticated server's endpoint or authentication clears its
stored credential or sign-in. Enter it again before reconnecting; Kestral does
not silently forward an existing secret to a changed destination.

## Security guidance

- A configured stdio command runs in the operating system's sandbox on Linux
  x86-64 and ARM64 (Bubblewrap), Windows (AppContainer), and macOS
  (`sandbox-exec`): the network is denied, and only the command and the absolute
  files it names are readable besides system runtime directories. Kestral
  refuses the normal connection when that isolation is unavailable.
  Relative script or asset paths are not available in sandboxed mode; use
  absolute paths or explicitly choose **Connect without isolation**. See
  [Backend sandbox]({{ internal_link_prefix }}{% link trust-model.md %}#backend-sandbox).
- Each configured stdio server gets a private writable data directory inside
  the Kestral profile (`mcp-stdio-data`). It starts in that directory.
- **Connect without isolation** is an explicit owner decision. It runs the
  command as the operating-system account, so the process can read files and
  use the network directly. Kestral still passes only `PATH` (and the Windows
  system-root variables) from its own environment, so a server that needs other
  variables or a relative path must be configured with absolute paths.
- Use HTTPS for remote servers outside the local machine.
- Kestral refuses authenticated plain HTTP except for loopback endpoints,
  rejects endpoint URLs containing user credentials, query parameters, or
  fragments, and does not follow HTTP redirects. Configure the final endpoint
  directly and keep credentials in the dedicated authentication setting.
- A remote endpoint is contacted from the host's network context and may
  intentionally be a loopback or private-network service. Connect only URLs
  you chose and trust; grants constrain tool calls, not where that server can
  respond from.
- Tool descriptions and read/write annotations are untrusted metadata. Grants
  and trusted-chrome decisions are the authority boundary.
- A permission proposal produced during an LLM or agent run is also untrusted
  until the host verifies its provenance and the user approves its exact grant
  through trusted chrome.
- A hung, crashing, malformed, or protocol-incompatible server fails its
  invocation or connection; it is not treated as successful.
- Everything a server says about signing in is checked first. Each address must
  use HTTPS, a server on the internet cannot send Kestral into your own network,
  redirects are not followed, and the details must be for exactly this server.
  This cannot tell you whether the provider deserves your account: read the
  address before you open the page.
- A transport credential may authorize more remote behavior than a Kestral
  grant exposes. Grants mediate calls through Kestral; they do not narrow the
  token's server-side scope or undo an external side effect.

Kestral supports MCP tools in the 0.1 series. MCP resources, prompts, and MCP Apps UI are
not imported.
