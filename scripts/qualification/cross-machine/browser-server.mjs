// Runs Chromium on machine B. The port is loopback-only there; the runner
// drives it through an SSH forward.
import { chromium } from "playwright";

const server = await chromium.launchServer({ channel: "chromium", headless: true, host: "127.0.0.1", port: 9333, wsPath: "/qualification" });
console.log(server.wsEndpoint());
