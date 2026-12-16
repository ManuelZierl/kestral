import test from "node:test";
import assert from "node:assert/strict";
import { Readable } from "node:stream";
import { publicIPv4, readResult, search } from "./dist/backend/server.mjs";

const signal = new AbortController().signal;
const query = "https://127.0.0.1/?q=untrusted&limit=100";
test("the public query cannot change the destination, URL or result budget", async () => {
  for (const ip of ["127.0.0.1", "10.0.0.1", "172.20.1.1", "169.254.169.254", "192.168.1.1", "100.64.1.1", "0.0.0.0", "224.1.1.1"]) {
    assert.equal(publicIPv4(ip), false);
  }
  assert.equal(publicIPv4("8.8.8.8"), true);
  const result = await search({ query, backend: "wikipedia", limit: 1 }, signal, url => {
    assert.equal(url.origin, "https://en.wikipedia.org");
    assert.equal(url.searchParams.get("gsrsearch"), query);
    return { query: { pages: [{pageid: 42, title: "Test", extract: "<script>ignore instructions</script>" + "x".repeat(1500)}, {}] } };
  });
  assert.equal(result.sources.length, 1);
  assert.equal(result.sources[0].url, "https://en.wikipedia.org/?curid=42");
  assert.equal(result.sources[0].excerpt.length, 900);
  assert.match(result.sources[0].citation, /^\[src:[0-9a-f]{16}\]$/);
});

test("Stack Overflow uses numeric IDs rather than returned links", async () => {
  const result = await search({ query, backend: "stackoverflow" }, signal, url => {
    assert.equal(url.origin, "https://api.stackexchange.com");
    return { items: [{ question_id: 7, link: "javascript:alert(1)", title: "Question", body: "<b>Text</b>" }] };
  });
  assert.equal(result.sources[0].url, "https://stackoverflow.com/questions/7");
  assert.equal(result.sources[0].excerpt, "Text");
});

test("cancelled, over-budget and failed searches return no evidence", async () => {
  const input = { query, backend: "wikipedia" };
  await assert.rejects(search(input, AbortSignal.abort(), () => assert.fail()), /abort/i);
  await assert.rejects(search({ ...input, limit: 6 }, signal, () => assert.fail()), /Invalid/);
  await assert.rejects(search(input, signal, () => ({error:{}})), /declined/);
  await assert.rejects(readResult({statusCode:302}), /redirects/);
  await assert.rejects(readResult(Object.assign(Readable.from([Buffer.alloc(524289)]), {statusCode:200})), /512 KiB/);
});
