// Joins one Windows and one Linux measurement into the evidence block that
// release validation reads, and applies the same ceilings:
//
//   node performance-block.mjs <version> <windows.json> <linux.json>
import { readFile } from "node:fs/promises";
import { desktopPerformance } from "../desktop-performance.mjs";

const [version, windowsPath, linuxPath] = process.argv.slice(2);
if (!linuxPath) throw new Error("usage: performance-block.mjs <version> <windows.json> <linux.json>");
const [windows, linux] = await Promise.all([windowsPath, linuxPath].map(async (path) =>
  JSON.parse(await readFile(path, "utf8")).measurement));
const block = `\`\`\`desktop-performance-v1\n${JSON.stringify({ windows, linux }, null, 2)}\n\`\`\``;
const summary = desktopPerformance(block, version);
console.log(block);
console.error(JSON.stringify(summary, null, 2));
