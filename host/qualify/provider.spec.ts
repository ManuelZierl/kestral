import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { command, expect, send, test } from "../e2e/fixtures";
import { answers, cancel, newChat, report, scorecard, slow, until, useModel } from "./model";

// Everyday tasks through the real Chat page and a real model. The answers are
// checked for one fact each, so a weak model fails visibly.
//
//   KESTRAL_QUALIFY_URL=http://127.0.0.1:8081/v1 KESTRAL_QUALIFY_MODEL=qwen npm run qualify:provider

test("everyday tasks", async ({ chat: page }, info) => {
  const directory = await mkdtemp(join(tmpdir(), "kestral-qualify-"));
  const { rows, task } = scorecard(page);

  try {
    await useModel(page);
    await newChat(page);
    await task("reasoning", /\b12\b/, "Anna has 3 boxes with 5 apples each. She gives away 3 apples. How many are left? Answer with one short sentence.");
    await task("follow-up", /\b6\b/, "She then gives away half of the rest. How many are left now? Answer with one short sentence.");
    await task("German", /Wien/, "Was ist die Hauptstadt von Österreich? Antworte in einem kurzen Satz.");
    await task("format", /City\s+Country\s+Rome/, "Make a Markdown table with the columns City and Country for Rome and Oslo. Only the table.");

    // A file only a tool can read.
    const file = join(directory, "locker.txt");
    await writeFile(file, "The locker code is 7319.\n");
    const resource = await command<{ resource_id: string }>(page, "register_file_resource", { path: file });
    const granting = command(page, "grant_file_resource_access", { holder: "chat", resourceId: resource.resource_id, operations: ["read"] });
    let granted = false;
    void granting.then(() => { granted = true; });
    await until(page, async () => expect(granted).toBe(true));
    await granting;
    await newChat(page);
    await task("file through a tool", /7319/, `Read the file resource ${resource.resource_id} with your file tool and tell me the locker code.`);

    // Cancelling must stop the reply soon and leave the chat usable.
    await newChat(page);
    await send(page, "Write a story of 2000 words about a lighthouse.");
    await expect(answers(page).first()).toContainText(/\p{L}{3}/u, { timeout: slow });
    await page.waitForTimeout(3000);
    const cancelled = Date.now();
    await cancel(page).click();
    await expect(cancel(page)).toBeHidden({ timeout: 30_000 });
    rows.push({ task: "cancel", result: "stopped", "first text": "", total: `${((Date.now() - cancelled) / 1000).toFixed(1)} s` });
    await task("after cancelling", /\b4\b|four/i, "What is 2 + 2? Answer with one number.");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
  await report(rows, info);
});
