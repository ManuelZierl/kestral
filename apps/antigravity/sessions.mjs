// Which ACP session continues which conversation. Entries hold a hash and a
// session ID, never message text. The CLI itself stores the conversation.
import { createHash, randomUUID } from "node:crypto";
import { lstat, mkdir, mkdtemp, readFile, readdir, realpath, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const MAX_SESSIONS = 20;
const DAY = 24 * 60 * 60 * 1000;
const WORKSPACE = /^w-[A-Za-z0-9]{6}$/;

export const digest = value => createHash("sha256").update(JSON.stringify(value)).digest("hex");
export const conversationKey = messages =>
  digest(messages.map(({ role, content }) => [role, String(content).trim()]));

export async function openSessions(home, base) {
  base ??= process.platform === "win32" ? join(home, "AppData", "Local", "Temp") : tmpdir();
  const owner = process.getuid?.();
  const path = join(base, `kestral-antigravity-${owner ?? "user"}`);
  await mkdir(path, { mode: 0o700, recursive: true });
  // A shared temporary directory lets another user create this path first.
  const info = await lstat(path);
  if (!info.isDirectory() || (owner !== undefined && (info.uid !== owner || (info.mode & 0o077) !== 0))) {
    throw new Error(`${path} is not a private directory. Remove it, then retry.`);
  }
  const root = await realpath(path);
  const discard = workspace => rm(workspace, { force: true, recursive: true, maxRetries: 3 }).catch(() => {});
  async function take(name) {
    const claimed = join(root, `claimed-${randomUUID()}`);
    try {
      await rename(join(root, name), claimed);
      const record = JSON.parse(await readFile(claimed, "utf8"));
      if (!WORKSPACE.test(record.workspace) || typeof record.session_id !== "string") return undefined;
      return { ...record, workspace: join(root, record.workspace) };
    } catch { return undefined; }
    finally { await rm(claimed, { force: true }); }
  }
  async function list() {
    const files = [];
    for (const name of await readdir(root)) {
      const info = await lstat(join(root, name)).catch(() => undefined);
      if (info) files.push({ name, age: Date.now() - info.mtimeMs });
    }
    return files.sort((a, b) => a.age - b.age);
  }
  return {
    root, discard,
    create: () => mkdtemp(join(root, "w-")),
    // A claim removes the entry, so an edited or branched thread that shares
    // this prefix cannot continue a session that already moved on.
    claim: key => take(`${key}.json`),
    async save(key, { session_id, workspace, instructions, model }) {
      const temporary = join(root, `claimed-${randomUUID()}`);
      await writeFile(temporary, JSON.stringify({ session_id, workspace: workspace.slice(root.length + 1), instructions }), { mode: 0o600 });
      await rename(temporary, join(root, `${key}.json`));
      if (model) await writeFile(join(root, "last-model"), model, { mode: 0o600 });
    },
    lastModel: () => readFile(join(root, "last-model"), "utf8").catch(() => undefined),
    async prune(limit = MAX_SESSIONS) {
      const files = await list();
      const entries = files.filter(({ name }) => /^[0-9a-f]{64}\.json$/.test(name));
      for (const { name } of entries.filter(({ age }, index) => index >= limit || age > 7 * DAY)) {
        const record = await take(name);
        if (record) await discard(record.workspace);
      }
      // Left behind by a task whose process was killed.
      const kept = new Set();
      for (const { name } of entries) {
        try { kept.add(JSON.parse(await readFile(join(root, name), "utf8")).workspace); }
        catch { /* removed above, or unreadable and dropped when claimed */ }
      }
      for (const { name, age } of files) {
        if (age > DAY && /^(w-|claimed-)/.test(name) && !kept.has(name)) await discard(join(root, name));
      }
    },
  };
}
