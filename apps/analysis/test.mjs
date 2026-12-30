import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { read, utils } from "@e965/xlsx";
import { unzipSync } from "fflate";
import { extractText, getDocumentProxy } from "unpdf";
import { analyze, defaults, inputFiles, settings, tools, typeOf } from "./dist/backend/server.mjs";

const input = (name, text) => ({ name, bytes: typeof text === "string" ? new TextEncoder().encode(text) : text });
const run = async (code, files = [], options = {}) => {
  const { printed, files: created } = await analyze({ code, files }, options);
  return { printed: printed.trimEnd(), files: Object.fromEntries(created.map(({ name, bytes }) => [name, bytes])) };
};
const print = async (expression, files) => JSON.parse((await run(`console.log(JSON.stringify(${expression}))`, files)).printed);
const text = bytes => new TextDecoder().decode(bytes);
const quick = { config: { ...defaults, max_seconds: 1 } };

const sales = input("sales.csv", "month,region,amount\nJan,North,10\nJan,South,4\nFeb,North,12.5\nFeb,South,6\n");

test("a CSV becomes a correct chart and a spreadsheet", async () => {
  const { files, printed } = await run(`
    const rows = readTable("sales.csv");
    const totals = Object.values(rows.reduce((all, row) => {
      (all[row.month] ??= { month: row.month, amount: 0 }).amount += row.amount;
      return all;
    }, {}));
    save("chart.svg", { title: "Sales", data: { values: totals }, mark: "bar", encoding: { x: { field: "month", type: "ordinal", sort: null }, y: { field: "amount", type: "quantitative" } } });
    save("sales.xlsx", { Data: rows, Totals: [...totals, { month: "All", amount: { formula: "SUM(B2:B3)", value: 32.5 } }] });
    console.log(totals);`, [sales]);
  assert.deepEqual(JSON.parse(printed), [{ month: "Jan", amount: 14 }, { month: "Feb", amount: 18.5 }]);
  const svg = text(files["chart.svg"]);
  assert.match(svg, /^<svg /);
  const bars = [...svg.matchAll(/aria-label="month: (\w+); amount: ([\d.]+)"/g)].map(([, month, amount]) => [month, Number(amount)]);
  assert.deepEqual(bars, [["Jan", 14], ["Feb", 18.5]]);
  const book = read(files["sales.xlsx"], { type: "array" });
  assert.deepEqual(book.SheetNames, ["Data", "Totals"]);
  assert.deepEqual(utils.sheet_to_json(book.Sheets.Data)[2], { month: "Feb", region: "North", amount: 12.5 });
  assert.equal(book.Sheets.Totals.B4.f, "SUM(B2:B3)");
  assert.equal(book.Sheets.Totals.B4.v, 32.5);
});

test("a PDF, Markdown, code and ZIP open and hold what was asked for", async () => {
  const { files } = await run(`
    const chart = { data: { values: [{ x: 1, y: 2 }, { x: 2, y: 4 }] }, mark: "line", encoding: { x: { field: "x", type: "quantitative" }, y: { field: "y", type: "quantitative" } } };
    save("report.pdf", ["# Größe & Überblick\\n\\nPrice: **5 €** for *all*.\\n\\n- one\\n- [x] two\\n\\n| a | b |\\n|---|--:|\\n| c | 7 |", { chart }, { table: [{ name: "Zoë", value: 0.1 + 0.2 }] }]);
    save("notes.md", "# Notes\\n");
    save("tool.py", "print('hi')\\n");
    save("all.zip", ["report.pdf", "notes.md"]);
    save("named.zip", { "folder/data.csv": [{ a: 1, b: "x,y" }] });`);
  const { text: pages } = await extractText(await getDocumentProxy(Uint8Array.from(files["report.pdf"])), { mergePages: true });
  for (const part of ["Größe & Überblick", "Price: 5 € for all.", "[x] two", "Zoë 0.3", "1 / 1"]) assert.ok(pages.includes(part), `${part} in ${pages}`);
  assert.equal(text(files["notes.md"]), "# Notes\n");
  const all = unzipSync(files["all.zip"]);
  assert.deepEqual(Object.keys(all), ["report.pdf", "notes.md"]);
  assert.deepEqual(all["report.pdf"], new Uint8Array(files["report.pdf"]));
  assert.equal(text(unzipSync(files["named.zip"])["folder/data.csv"]), 'a,b\n1,"x,y"');
  assert.deepEqual(["a.xlsx", "a.PDF", "a.py", "a"].map(typeOf), ["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "application/pdf", "application/octet-stream", "application/octet-stream"]);
});

test("tables keep what a number would lose", async () => {
  const german = input("umsatz.csv", "\uFEFFPLZ;Betrag;Menge;Telefon;Leer;Datum;Betrag\n01067;1.234,50;3;+4930123;;2025-03-01;1\n80331;-7,25;;+4989456;;2025-03-02;2\n");
  assert.deepEqual(await print("readTable(files[0])", [german]), [
    { PLZ: "01067", Betrag: 1234.5, Menge: 3, Telefon: "+4930123", Leer: "", Datum: "2025-03-01", Betrag_2: 1 },
    { PLZ: "80331", Betrag: -7.25, Menge: null, Telefon: "+4989456", Leer: "", Datum: "2025-03-02", Betrag_2: 2 },
  ]);
  const grouped = input("a.csv", 'id,n,odd\n12345678901234567890,"1,200",1.234\n1,7,5\n');
  assert.deepEqual(await print("readTable('a.csv')", [grouped]), [{ id: "12345678901234567890", n: 1200, odd: 1.234 }, { id: "1", n: 7, odd: 5 }]);
  assert.deepEqual(await print("readText('w.txt')", [input("w.txt", Uint8Array.of(0x47, 0x72, 0xfc, 0xdf, 0x65))]), "Grüße");
  assert.deepEqual(await print("readText('u.txt')", [input("u.txt", Uint8Array.of(0xff, 0xfe, 0x41, 0, 0xac, 0x20))]), "A€");
  const { files } = await run('save("d.xlsx", { "A/B": [{ day: new Date(Date.UTC(2025, 1, 28)), code: "=1+1", n: 2 }], Two: [["x"], [true]] })');
  const back = [input("d.xlsx", files["d.xlsx"])];
  assert.deepEqual(await print('[sheetNames("d.xlsx"), readTable("d.xlsx"), readTable("d.xlsx", { sheet: "Two" })]', back),
    [["A B", "Two"], [{ day: "2025-02-28", code: "=1+1", n: 2 }], [{ x: true }]]);
  assert.equal(read(files["d.xlsx"], { type: "array" }).Sheets["A B"].B2.f, undefined, "text never becomes a formula");
  await assert.rejects(run("readTable('b.csv')", [input("b.csv", "a,b\n1,2,3\n")]), /2 column names, but a row has 3 values/);
});

test("the same program gives the same files", async () => {
  const program = `
    const values = Array.from({ length: 5 }, (_, x) => ({ x, y: Math.random() }));
    console.log(values);
    save("a.svg", { data: { values }, mark: "point", encoding: { x: { field: "x", type: "quantitative" }, y: { field: "y", type: "quantitative" } } });
    save("b.zip", ["a.svg"]);`;
  assert.deepEqual(await run(program), await run(program));
});

test("a program reaches nothing but its input", async () => {
  const names = ["process", "require", "fetch", "XMLHttpRequest", "WebSocket", "Worker", "Deno", "WebAssembly", "std", "os", "__host"];
  assert.deepEqual(await print(`[${names.map(name => `typeof globalThis[${JSON.stringify(name)}]`)}]`), names.map(() => "undefined"));
  assert.equal(await print('(() => {}).constructor("return typeof process")()'), "undefined");
  await assert.rejects(run('await import("node:fs")'), /could not load|not available|module/i);
  await assert.rejects(run('import fs from "node:fs"'), /SyntaxError/);
  await assert.rejects(run('readText("/etc/passwd")', [sales]), /no input file named "\/etc\/passwd"\. Input files: "sales\.csv"/);
  await assert.rejects(run('readText("../secret")'), /This run has no input files/);
  for (const name of ["../a.txt", "/a.txt", "a/b.txt", "a\\b.txt", ".hidden", "C:x", "nul.txt", "a\u202etxt.exe", " a", "x".repeat(121), ""]) {
    await assert.rejects(run(`await save(${JSON.stringify(name)}, "x")`), /Not a file name|needs a file name/, name);
  }
  for (const name of ["../a.txt", "a/../../b", "C:/x", "/"]) await assert.rejects(run(`await save("z.zip", { ${JSON.stringify(name)}: "x" })`), /Not a file name/, name);
  await assert.rejects(run('await save("c.svg", { data: { url: "https://example.com/a.csv" }, mark: "bar" })'), /cannot load data/);
  await assert.rejects(run('await save("c.png", { mark: "bar" })'), /cannot create \.png/);
  const cut = await run('files.length = 5; console.log(files.length)', [sales]).catch(error => error.message);
  assert.match(String(cut.printed ?? cut), /^1$|read-only|not extensible|Cannot/);
});

test("runs end at their limits and leave nothing", async () => {
  await assert.rejects(run("while (true) {}", [], quick), /longer than 1 seconds/);
  await assert.rejects(run("for (;;) await null", [], quick), /longer than 1 seconds/);
  await assert.rejects(run("const again = () => setTimeout(again); again(); await new Promise(() => {})", [], quick), /longer than 1 seconds/);
  await assert.rejects(run("/^(a+)+$/.test('a'.repeat(40) + 'b')", [], quick), /longer than 1 seconds/);
  await assert.rejects(run("await new Promise(() => {})"), /never happens/);
  await assert.rejects(run("const all = []; for (;;) all.push(new Array(1e5).fill(1.5))", [], { config: { ...defaults, max_memory_mib: 128 } }), /more than 128 MiB of memory/);
  await assert.rejects(run("new Uint8Array(3e9)"), /memory|length/i);
  await assert.rejects(run("const deep = () => deep() + 1; deep()"), /RangeError|stack/i);
  await assert.rejects(run('await save("big.bin", new Uint8Array(6 * 1024 * 1024))'), /5 MiB together/);
  await assert.rejects(run('for (let i = 0; i < 21; i++) await save(`${i}.txt`, "x")'), /20 files/);
  const { printed } = await run('for (let i = 0; i < 1e4; i++) console.log("0123456789")');
  assert.ok(printed.length < 12_100 && printed.endsWith("[output cut]"));
});

test("a failure names its line and what was printed", async () => {
  await assert.rejects(run('console.log("before");\nconst rows = [];\nrows[0].name;'), error => {
    assert.match(error.message, /^TypeError: .*\(line 3\)\nOutput before that:\nbefore/);
    return true;
  });
  await assert.rejects(run('save("a.pdf", undefined)'), /given nothing to save/);
  const { printed } = await run('save("a.svg", { data: { values: [{ a: 1 }] }, mark: "bar", encoding: { y: { field: "wrong", type: "quantitative" } } })');
  assert.doesNotMatch(printed, /undefined is/);
});

test("a cancelled run stops at once", async () => {
  const controller = new AbortController();
  const started = performance.now();
  const running = run("while (true) {}", [], { signal: controller.signal });
  setTimeout(() => controller.abort(), 300);
  await assert.rejects(running, /cancelled/);
  assert.ok(performance.now() - started < 2000);
});

test("only the named files are accepted, and settings are checked", () => {
  const file = { name: "a.txt", size_bytes: 1, content_base64: "YQ==" };
  assert.equal(text(inputFiles(["a.txt"], [file])[0].bytes), "a");
  for (const [names, handed] of [[["a.txt"], []], [[], [file]], [["b.txt"], [file]], [["a.txt"], [{ ...file, size_bytes: 2 }]]]) {
    assert.throws(() => inputFiles(names, handed), /did not hand over/);
  }
  assert.deepEqual(settings(), defaults);
  for (const bad of [{ max_seconds: 0 }, { max_seconds: 51 }, { max_memory_mib: 1.5 }, { other: 1 }, null, []]) assert.throws(() => settings(bad), /invalid/);
});

test("the server answers calls, errors and cancellation", async () => {
  const server = spawn(process.execPath, [fileURLToPath(new URL("dist/backend/server.mjs", import.meta.url))], { stdio: ["pipe", "pipe", "inherit"] });
  const waiting = new Map();
  createInterface({ input: server.stdout }).on("line", line => {
    const message = JSON.parse(line);
    waiting.get(message.id)?.(message);
  });
  let id = 0;
  const send = (method, params) => server.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method, params })}\n`);
  const ask = (method, params) => new Promise(resolve => {
    waiting.set(++id, resolve);
    server.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
  });
  const call = (args, meta) => ask("tools/call", { name: "analysis.run", arguments: args, _meta: { "kestral/app-config": meta } });
  try {
    assert.equal((await ask("initialize", { protocolVersion: "2025-06-18" })).result.serverInfo.name, "analysis");
    assert.deepEqual((await ask("tools/list", {})).result.tools, tools);
    const code = 'save("a.txt", readText("in.txt").toUpperCase()); return 42;';
    const { result } = await call({ code, files: ["in.txt"], _kestral: { files: [{ name: "in.txt", size_bytes: 2, content_base64: "aGk=" }] } });
    const { output, files, record } = result.structuredContent;
    assert.equal(output, "42");
    assert.deepEqual(files, [{ name: "a.txt", mime_type: "text/plain", content_base64: "SEk=" }]);
    assert.equal(record.code, code);
    assert.deepEqual(record.inputs, [{ name: "in.txt", sha256: createHash("sha256").update("hi").digest("hex") }]);
    assert.match((await call({ code: "1", files: ["in.txt"] })).result.content[0].text, /did not hand over/);
    assert.match((await call({ code: "while (true) {}" }, { max_seconds: 5, max_memory_mib: 9 })).result.content[0].text, /setting max_memory_mib is invalid/);
    const endless = [call({ code: "while (true) {}" }), call({ code: "while (true) {}" })];
    const [first] = [id - 1];
    assert.match((await call({ code: "1" })).result.content[0].text, /already running/);
    for (const requestId of [first, first + 1]) send("notifications/cancelled", { requestId });
    for (const answer of await Promise.all(endless)) assert.match(answer.result.content[0].text, /cancelled/);
    assert.equal((await call({ code: "return 1" })).result.isError, undefined);
  } finally {
    server.kill();
  }
});

test("the package pins every file it runs", async () => {
  const { integrity, manifest, backend, consumer_grant_requests: [{ request }] } = JSON.parse(await readFile(new URL("dist/app.json", import.meta.url), "utf8"));
  for (const [file, digest] of Object.entries(integrity.assets)) {
    assert.equal(digest, `sha256-${createHash("sha256").update(await readFile(new URL(`dist/${file}`, import.meta.url))).digest("hex")}`, file);
  }
  assert.equal(manifest.capabilities[0].input_schema["x-kestral-attached-files-v1"], true);
  assert.equal(backend.authority_mode, "sandboxed");
  assert.equal(request.condition, "notify");
});
