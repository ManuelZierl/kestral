import assert from "node:assert/strict";
import { mkdir, readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { chromium } from "playwright";

import { Client } from "./client.mjs";
import { Evidence } from "./evidence.mjs";
import { Machine, quote } from "./machine.mjs";

/** The two provisioned machines, and what both scenarios do with them. */
export class Deployment {
  /** The browser connection to machine B and the owner's current client. */
  browser = null;
  client = null;

  static async load(configPath) {
    return new Deployment(JSON.parse(await readFile(configPath, "utf8")));
  }

  constructor(config) {
    this.config = config;
    this.origin = config.origin;
    this.hostname = new URL(config.origin).hostname;
    this.backend = new Machine("backend", config.backend.shell);
    this.browserMachine = new Machine("browser", config.browser.shell);
    // The published v0.1.0-alpha.1 differs from later builds in a few steps.
    this.isAlpha1 = config.record.candidate.release === "v0.1.0-alpha.1";
  }

  evidence(path, scenario) {
    return new Evidence(path, { scenario, ...this.config.record }, async (id) => {
      if (!this.client) return;
      const directory = join(dirname(path), "failure");
      await mkdir(directory, { recursive: true });
      await this.client.page.screenshot({ path: join(directory, `${id}.png`) });
      console.error("browser problems:", await this.client.takeProblems());
    });
  }

  /** Runs a command on machine A as the account that owns the backend's data. */
  asOwner(command) {
    return this.backend.run(`sudo -iu ${this.config.backend.account} -- bash -c ${quote(command)}`);
  }

  ownerCommand(subcommand) {
    const { data_dir: dataDir, install_dir: installDir } = this.config.backend;
    return `export KESTRAL_DATA_DIR=${quote(dataDir)} && ${installDir}/host-server owner ${subcommand}`;
  }

  async pairingCode() {
    const output = await this.asOwner(this.ownerCommand("pair"));
    const code = output.match(/valid for 10 minutes\): (\S+)/)?.[1];
    assert.ok(code, "owner pair must print a one-time code");
    return code;
  }

  /** curl on machine B, ignoring any proxy so it measures the LAN path. */
  curl(args) {
    return this.browserMachine.try(`curl --noproxy '*' --silent --show-error --max-time 15 ${args}`);
  }

  async status(args) {
    return (await this.curl(`--output /dev/null --write-out '%{http_code}' ${args}`)).stdout;
  }

  /** Status codes machine B gets when it replays one session cookie outside the browser. */
  async replay(cookie) {
    const header = `--header ${quote(`Cookie: ${cookie.name}=${cookie.value}`)} --header ${quote(`Origin: ${this.origin}`)}`;
    return {
      list_apps: await this.status(`${header} --json '{}' ${this.origin}/api/invoke/list_apps`),
      // The event stream stays open for a valid session, so only its headers matter.
      events_stream: await this.status(`${header} --head --request GET ${this.origin}/api/events/stream`),
    };
  }

  async connectBrowser() {
    this.browser = await chromium.connect(this.config.browser.ws);
  }

  async restartBrowser() {
    await this.browser?.close();
    await this.browserMachine.run(this.config.browser.restart_command);
    await this.connectBrowser();
  }

  async openClient() {
    this.client = await Client.open(this.browser, this.origin);
    return this.client;
  }

  /**
   * Grants what Daily Review itself asks for. The optional Chat integrations
   * are declined; the app must work without them.
   */
  async approveInstall() {
    if (this.isAlpha1) {
      await this.client.answer(/Review requested permissions .*Daily Review/, "Grant selected");
      await this.declineAgainAfterStart();
    } else {
      await this.client.answer(
        /Review requested permissions .*Daily Review .*daily-review\/list_tasks .*daily-review\/propose_task_title/,
        "Grant selected",
        { withhold: /Let Chat use Daily Review/ },
      );
    }
  }

  /** v0.1.0-alpha.1 asks again whenever the backend starts the app; later builds remember the answer. */
  async declineAgainAfterStart() {
    if (!this.isAlpha1) return;
    await this.client.answer(/Permission request Chat .*daily-review\/list_tasks/, "Don't allow");
    await this.client.answer(/Permission request Chat .*daily-review\/propose_task_title/, "Don't allow");
  }

  /** Runs owner steps that must not produce a single failure in the browser. */
  async withoutProblems(run) {
    await this.client.takeProblems();
    await run();
    assert.deepEqual(await this.client.takeProblems(), [], "the browser client reported failures");
  }

  async close() {
    await this.client?.context.close();
    await this.browser?.close();
  }
}
