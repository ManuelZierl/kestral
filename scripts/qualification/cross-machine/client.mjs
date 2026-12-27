import assert from "node:assert/strict";

/**
 * Drives the released browser client the way an owner does: visible controls
 * only. The page and its virtual passkey live in the browser on machine B.
 */
export class Client {
  static async open(browser, origin) {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await context.newPage();
    page.setDefaultTimeout(30_000);
    const client = new Client(context, page, origin);
    const cdp = await context.newCDPSession(page);
    await cdp.send("WebAuthn.enable");
    await cdp.send("WebAuthn.addVirtualAuthenticator", {
      options: {
        protocol: "ctap2",
        transport: "internal",
        hasResidentKey: true,
        hasUserVerification: true,
        isUserVerified: true,
        automaticPresenceSimulation: true,
      },
    });
    return client;
  }

  /** Commands the backend refused because too many already ran. */
  refusedForLoad = 0;
  /** Pending descriptions of failed responses and browser errors; `null` when expected. */
  #problems = [];

  constructor(context, page, origin) {
    this.context = context;
    this.page = page;
    this.origin = origin;
    page.on("response", (response) => {
      if (response.status() >= 400) this.#problems.push(this.#describeFailure(response));
    });
    page.on("pageerror", (error) => this.#problems.push(`page error: ${error.message}`));
    page.on("console", (message) => {
      // The browser logs every failed response as well; `response` already covers those.
      if (message.type() === "error" && !message.text().startsWith("Failed to load resource")) {
        this.#problems.push(`console: ${message.text()}`);
      }
    });
  }

  /**
   * Two refusals happen before a command runs and are not failures by
   * themselves: background reads fail fast while the kernel works, and the
   * backend limits concurrent commands. The latter are counted for the record.
   */
  async #describeFailure(response) {
    // A page that moved on can leave a response unfinished for good.
    const unread = new Promise((resolve) => setTimeout(resolve, 5_000, "(body not received)"));
    const body = await Promise.race([response.text().catch(() => "(body not received)"), unread]);
    if (response.status() === 400 && /kernel[ _]busy/.test(body)) return null;
    if (response.status() === 429 && body.includes("too many host commands")) {
      this.refusedForLoad += 1;
      return null;
    }
    return `HTTP ${response.status()} ${new URL(response.url()).pathname}: ${body.slice(0, 300)}`;
  }

  /** Failures the owner's browser saw since the last call. */
  async takeProblems() {
    return (await Promise.all(this.#problems.splice(0))).filter(Boolean);
  }

  /** A reload discards answers that are still arriving, so read them first. */
  async reload() {
    await Promise.all(this.#problems);
    await this.page.reload();
  }

  button(name) {
    return this.page.getByRole("button", { name, exact: true });
  }

  signInButton() {
    return this.button("Sign in with passkey");
  }

  async load() {
    await this.page.goto(this.origin);
    await this.signInButton().waitFor();
  }

  async pair(code) {
    await this.page.getByLabel("Pairing code").fill(code);
    await this.button("Pair this browser").click();
    await this.#shell();
  }

  async signIn() {
    await this.signInButton().click();
    await this.#shell();
  }

  async signOut() {
    // Later builds ask before they erase unsent text; v0.1.0-alpha.1 does not.
    this.page.once("dialog", (dialog) => dialog.accept());
    await this.button("Sign out").click();
    await this.signInButton().waitFor();
  }

  async #shell() {
    await this.page.getByRole("navigation", { name: "Primary" }).waitFor();
  }

  /**
   * Answers the next trusted-chrome dialog after checking what it asks. An
   * install lists every permission; `withhold` unticks the matching ones.
   */
  async answer(expected, button, { withhold } = {}) {
    const dialog = this.page.getByRole("alertdialog");
    await dialog.waitFor();
    // Current builds keep the exact action and resource ids folded away here.
    const details = dialog.getByText("Ids and details", { exact: true });
    if (await details.count()) await details.click();
    const request = (await dialog.innerText()).replace(/\s+/g, " ").trim();
    assert.match(request, expected, "unexpected approval request");
    if (withhold) {
      const items = await dialog.getByRole("listitem").filter({ hasText: withhold }).getByRole("checkbox").all();
      assert.ok(items.length > 0, "no permission to withhold");
      for (const item of items) await item.uncheck();
    }
    await dialog.getByRole("button", { name: button, exact: true }).click();
    // The dialog can be replaced by the next request, so wait for this text to
    // go. The countdown and the button's "Working…" below it change earlier.
    await this.page.waitForFunction(
      (text) => {
        const shown = (document.querySelector("[role=alertdialog]")?.innerText ?? "").replace(/\s+/g, " ").trim();
        return shown.split("Left unanswered")[0] !== text;
      },
      request.split("Left unanswered")[0],
    );
    return request;
  }

  /** Opens a sidebar destination and waits until it has loaded without an error. */
  async view(name) {
    await this.page.getByRole("navigation", { name: "Primary" }).getByRole("button", { name, exact: true }).click();
    await this.page.locator("header.topbar").getByRole("heading", { name, exact: true }).waitFor();
    await this.page.waitForFunction(() => !/(^|\n)Loading\b/.test(document.body.innerText));
    const alerts = await this.page.getByRole("alert").allInnerTexts();
    assert.deepEqual(alerts, [], `${name} shows an error`);
  }

  async settings(section) {
    await this.view("Settings");
    await this.page.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: section, exact: true }).click();
  }

  /** What the backend says about this browser's own session. */
  async authStatus() {
    return this.page.evaluate(async () => (await fetch("/api/auth/status")).json());
  }

  async sessionCookie() {
    const [cookie, ...rest] = await this.context.cookies(`${this.origin}/api/`);
    assert.ok(cookie && rest.length === 0, "the signed-in browser must hold exactly one owner cookie");
    return cookie;
  }

  async sendChat(message) {
    await this.page.getByLabel("chat message").fill(message);
    await this.button("send message").click();
  }
}
