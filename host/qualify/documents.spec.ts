import { readdir } from "node:fs/promises";
import { join } from "node:path";

import { command, expect, test } from "../e2e/fixtures";
import { newChat, report, scorecard, slow, useModel } from "./model";

// The real Documents app: attach its fixtures to a message and ask a real model.
//
//   KESTRAL_QUALIFY_DOCUMENTS  the built package, apps/documents/dist
//   KESTRAL_QUALIFY_FILES      the folder that apps/documents/fixtures.py wrote
const { KESTRAL_QUALIFY_DOCUMENTS: packageDir, KESTRAL_QUALIFY_FILES: folder } = process.env;

test("attached documents", async ({ chat: page }, info) => {
  test.skip(!packageDir || !folder, "needs a built Documents package");
  await useModel(page);
  const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
  const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
  await page.getByRole("button", { name: "Grant selected" }).click();
  await installing;
  const { rows, task } = scorecard(page);
  await newChat(page);
  const names = (await readdir(folder!)).filter((name) => /\.(pdf|docx|xlsx)$/.test(name));
  const started = Date.now();
  await page.locator("form.composer input[type=file]").setInputFiles(names.map((name) => join(folder!, name)));
  await expect(page.getByText("read by Documents")).toHaveCount(names.length, { timeout: slow });
  console.log(`${names.length} documents read in ${((Date.now() - started) / 1000).toFixed(1)} s`);
  await task("text PDF", /^(?![\s\S]*641)[\s\S]*702[\s\S]*annual-report\.pdf/, "How many thousand tonnes did the north quay handle in 2025? Give only this number and the source.");
  await task("scanned PDF", /1,?318[.,]50[\s\S]*invoice-scan\.pdf/, "What is the total due to Tolland Pumps? Name the source.");
  await task("Word table", /45 min[\s\S]*support-handbook\.docx/, "How fast is the first response on the Gold plan? Name the source.");
  await task("spreadsheet", /412[\s\S]*operations\.xlsx/, "How many overtime hours did Logistics record? Name the source.");
  await task("German question", /214[\s\S]*annual-report\.pdf/, "Wie viele Personen beschäftigte die Hafenbehörde Ende des Jahres? Nenne die Quelle.");
  await task("not in the documents", /not|n't|no /i, "What is the salary of the harbour director?");
  await report(rows, info);
});
