import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("$lib/hostTransport", () => ({
  cancelRemoteConnection: vi.fn(),
  HOST_UNREACHABLE_MESSAGE: "Can't reach your Kestral host. Retrying…",
  hostUnreachable: { subscribe: (run: (unreachable: boolean) => void) => (run(false), () => {}) },
  pairRemoteConnection: vi.fn(),
  remoteSessionEnded: { subscribe: (run: (ended: boolean) => void) => (run(false), () => {}) },
  remoteUrlDefault: vi.fn(() => "http://localhost:1420"),
  signInRemoteConnection: vi.fn(),
}));
vi.mock("$lib/remotePasskeys", () => ({
  passkeysAvailable: vi.fn(() => true),
}));

import { CommandError, PairingCodeUsedError } from "$lib/commandError";
import { pairRemoteConnection, signInRemoteConnection } from "$lib/hostTransport";
import RemoteConnection from "./RemoteConnection.svelte";

describe("browser Host URL connection screen", () => {
  beforeEach(() => vi.clearAllMocks());

  it("shows the same-origin default and explains when it needs an API proxy", async () => {
    render(RemoteConnection, { onConnected: vi.fn() });

    const input = screen.getByLabelText("Host URL") as HTMLInputElement;
    expect(input.value).toBe("http://localhost:1420");
    expect(input.getAttribute("aria-describedby")).toBe("host-url-help");
    expect(screen.getByText(/Usually this is the address of this page/)).toBeTruthy();
    expect(screen.getByText(/http:\/\/localhost:4310/)).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Sign in with passkey" }));
    await waitFor(() => expect(signInRemoteConnection).toHaveBeenCalledWith("http://localhost:1420"));
  });

  it("uses a separately served backend address entered by the user", async () => {
    render(RemoteConnection, { onConnected: vi.fn() });

    await fireEvent.input(screen.getByLabelText("Host URL"), {
      target: { value: "http://localhost:4310" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Sign in with passkey" }));

    await waitFor(() => expect(signInRemoteConnection).toHaveBeenCalledWith("http://localhost:4310"));
  });

  it("gives actionable guidance when the backend cannot be reached", async () => {
    vi.mocked(signInRemoteConnection).mockRejectedValueOnce(
      new CommandError("host_unreachable", "Failed to fetch", false),
    );
    render(RemoteConnection, { onConnected: vi.fn() });

    await fireEvent.click(screen.getByRole("button", { name: "Sign in with passkey" }));

    const error = await screen.findByRole("alert");
    expect(error.textContent).toContain("Could not connect to the Kestral backend");
    expect(error.textContent).toContain("HOST_REMOTE_ORIGIN");
  });

  describe("Check connection", () => {
    afterEach(() => vi.unstubAllGlobals());

    function stubFetch(result: Response | Error) {
      const request = vi.fn(async () => {
        if (result instanceof Error) throw result;
        return result;
      });
      vi.stubGlobal("fetch", request);
      return request;
    }

    async function checkConnection(hostUrl?: string) {
      render(RemoteConnection, { onConnected: vi.fn() });
      if (hostUrl !== undefined) {
        await fireEvent.input(screen.getByLabelText("Host URL"), { target: { value: hostUrl } });
      }
      await fireEvent.click(screen.getByRole("button", { name: "Check connection" }));
      return screen.findByRole("status");
    }

    it("reports a reachable API and the next pairing step without signing in", async () => {
      const request = stubFetch(Response.json({ paired: false, authenticated: false }));
      // The page also asks once on opening, to lead with the likely step.
      request.mockImplementation(async () => Response.json({ paired: false, authenticated: false }));

      const status = await checkConnection();

      expect(request).toHaveBeenCalledWith("http://localhost:1420/api/auth/status", { credentials: "include" });
      expect(status.textContent).toBe(
        "Kestral API reachable. Create a pairing code on the host to register the first passkey.",
      );
      expect(status.classList.contains("check-error")).toBe(false);
      expect(signInRemoteConnection).not.toHaveBeenCalled();
    });

    it("refuses plain HTTP on the LAN before contacting the host", async () => {
      const request = stubFetch(Response.json({ paired: true, authenticated: false }));

      const status = await checkConnection("http://kestral.home.arpa");

      // Only the check made on opening, for the page's own loopback address.
      expect(request.mock.calls.every((call: unknown[]) => String(call[0]).startsWith("http://localhost:1420"))).toBe(true);
      expect(status.textContent).toContain("Remote passkeys require HTTPS");
      expect(status.textContent).toContain("LAN HTTP is not a secure alternative");
      expect(status.classList.contains("check-error")).toBe(true);
    });

    it("points at DNS, certificate trust and firewall when the host is unreachable", async () => {
      stubFetch(new TypeError("Failed to fetch"));

      const status = await checkConnection("https://kestral.home.arpa");

      expect(status.textContent).toContain("The Kestral API could not be reached");
      expect(status.textContent).toContain("DNS, HTTPS certificate trust, firewall");
      expect(status.classList.contains("check-error")).toBe(true);
    });

    it("explains an origin mismatch when the backend rejects this browser", async () => {
      stubFetch(new Response(null, { status: 403 }));

      const status = await checkConnection("https://kestral.home.arpa");

      expect(status.textContent).toContain("rejected this browser origin");
      expect(status.textContent).toContain("HOST_REMOTE_ORIGIN must exactly match");
      expect(status.classList.contains("check-error")).toBe(true);
    });

    it("warns on opening when the host only accepts another address", async () => {
      stubFetch(Response.json({ paired: true, authenticated: false, origin: "https://kestral.home.arpa" }));
      render(RemoteConnection, { onConnected: vi.fn() });

      expect((await screen.findByRole("status")).textContent).toContain("only accepts sign-in from https://kestral.home.arpa");
    });

    it("clears a previous result when the Host URL changes", async () => {
      stubFetch(new Response(null, { status: 404 }));

      const status = await checkConnection("https://kestral.home.arpa");
      expect(status.textContent).toContain("does not serve the Kestral API");

      await fireEvent.input(screen.getByLabelText("Host URL"), { target: { value: "https://other.home.arpa" } });
      expect(screen.queryByRole("status")).toBeNull();
    });
  });

  it("says in plain words that a cancelled pairing used up its code", async () => {
    vi.mocked(pairRemoteConnection).mockRejectedValueOnce(
      new PairingCodeUsedError(
        new DOMException("The operation either timed out or was not allowed. See: https://www.w3.org/", "NotAllowedError"),
      ),
    );
    render(RemoteConnection, { onConnected: vi.fn() });
    await fireEvent.input(screen.getByLabelText("Pairing code"), { target: { value: "code" } });
    await fireEvent.click(screen.getByRole("button", { name: "Pair this browser" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("No passkey was created. The pairing code is now used up.");
    expect(alert.textContent).not.toContain("w3.org");
    expect((screen.getByLabelText("Pairing code") as HTMLInputElement).value).toBe("");
  });

  it("says the same when the host refuses the new passkey, but keeps a code it never took", async () => {
    vi.mocked(pairRemoteConnection)
      .mockRejectedValueOnce(new CommandError("host_unreachable", "Failed to fetch", false))
      .mockRejectedValueOnce(new PairingCodeUsedError(new Error("passkey registration failed")));
    render(RemoteConnection, { onConnected: vi.fn() });
    const code = screen.getByLabelText("Pairing code") as HTMLInputElement;
    await fireEvent.input(code, { target: { value: "code" } });

    await fireEvent.click(screen.getByRole("button", { name: "Pair this browser" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Could not connect");
    expect(code.value).toBe("code");

    await fireEvent.click(screen.getByRole("button", { name: "Pair this browser" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe(
      "passkey registration failed The pairing code is now used up. Run host-server owner pair for a new one.",
    ));
    expect(code.value).toBe("");
  });
});
