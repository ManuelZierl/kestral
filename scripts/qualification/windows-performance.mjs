// Runs as a standard account: installs or extracts the one Windows artifact in
// the given directory and measures it with performance.mjs.
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { sha256 } from "./evidence.mjs";

const [artifacts, output] = process.argv.slice(2);
const here = dirname(fileURLToPath(import.meta.url));
const context = JSON.parse(readFileSync(join(here, "context.json"), "utf8"));
const [name] = readdirSync(artifacts);
const artifact = join(artifacts, name);
const portable = name.endsWith(".zip");
let binary;
if (portable) {
  const directory = join(process.env.USERPROFILE, "Kestral portable");
  execFileSync("powershell.exe", ["-NoProfile", "-Command",
    `$ProgressPreference = 'SilentlyContinue'; Expand-Archive -LiteralPath '${artifact}' -DestinationPath '${directory}'`]);
  binary = join(directory, "kestral.exe");
} else {
  execFileSync(artifact, ["/S"]);
  binary = join(process.env.LOCALAPPDATA, "Kestral", "kestral.exe");
}
execFileSync(process.execPath, [join(here, "performance.mjs"), binary, artifact, await sha256(artifact), context.source,
  join(output, `windows-${portable ? "portable" : "nsis"}.json`)], { stdio: "inherit", env: { ...process.env, ...context.env } });
