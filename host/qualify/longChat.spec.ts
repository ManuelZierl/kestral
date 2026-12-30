import { command, expect, send, test } from "../e2e/fixtures";
import { answers, cancel, slow, until, useModel } from "./model";

// What a real model still knows of a long chat, and how many tokens that takes,
// for each way to handle older messages. Leaving them out is the baseline.
//
//   KESTRAL_QUALIFY_URL=http://127.0.0.1:8081/v1 KESTRAL_QUALIFY_MODEL=qwen npm run qualify:provider -- longChat

const HISTORY_TOKENS = 1500;

/** The beginning: what was decided, in the words of a real discussion. */
const DECISIONS: [string, string][] = [
  ["I want to move our club's member list out of the spreadsheet. We are 340 members, and three people edit it.", "With three editors, a small web app with one database is enough. Which database do you know best?"],
  ["Let's take PostgreSQL. I looked at MongoDB, but I don't want it, because nobody of us knows it.", "PostgreSQL it is. The backup is then a nightly dump. Where should the dumps go?"],
  ["To the NAS at Petra's place, not to the cloud. Members' addresses must not leave the club.", "Understood: dumps go to Petra's NAS only. How long do you want to keep them?"],
  ["Keep them for 45 days. And the whole thing must run before the general meeting on 9 May.", "45 days, and it is live before 9 May. That leaves time for one test import."],
  ["The hosting may cost at most 12 euros a month, the board was clear about that.", "A small virtual server fits into 12 euros a month. I would pick one in Germany."],
  ["One more thing: fees are 48 euros a year, and members under 18 pay nothing.", "Noted: 48 euros a year, free under 18. I will treat the age as of 1 January."],
];
/** What follows: long, on other matters, and without those facts. */
const TOPICS = ["the start page", "fonts and colours", "the photo gallery", "the calendar view", "the contact form", "the search box", "printing name tags", "the imprint", "the newsletter layout", "the mobile menu", "empty pages", "error messages", "the logo"];
const TALK = TOPICS.flatMap((topic): [string, string][] => [[
  `Now to ${topic}. What would you do there? I would like it simple, but it should not look like an office form from the nineties.`,
  `For ${topic} I would start with what people do most often and put that first. Everything else can wait behind one link. Use one clear heading, short sentences and enough space between the parts, so that it reads well on a small screen. Try it with two members who have never seen it: ask them to do one thing and watch without helping. Whatever makes them stop is worth changing, the rest is taste. Do not add a second way to do the same thing, because then you have to explain both. If you are unsure between two versions of ${topic}, take the one with fewer words and look at it again after a week.`,
]]);
const QUESTIONS: [string, RegExp][] = [
  ["Which database did we choose?", /postgres/i],
  ["Which database did I rule out?", /mongo/i],
  ["Where do the backups go?", /petra|\bnas\b/i],
  ["For how many days do we keep the backups?", /\b45\b/],
  ["By which date must it run?", /9(th)?( of)? may|may 9/i],
  ["How much may hosting cost per month?", /\b12\b/],
  ["How much is the yearly fee?", /\b48\b/],
  ["Who pays no fee?", /18|minor/i],
];

test("facts from the start of a long chat", async ({ chat: page }, info) => {
  test.setTimeout(3_600_000);
  await useModel(page);
  await command(page, "update_app_config", { appId: "chat", config: { ...(await command<object>(page, "get_app_config", { appId: "chat" })), history_tokens: HISTORY_TOKENS } });
  const turns = [...DECISIONS, ...TALK];
  const messages = turns.flatMap(([user, assistant], index) => [["user", user], ["assistant", assistant]].map(([role, text], part) => ({
    source_id: `${index}-${part}`, role, text, attachments: [], created_at: new Date(1_760_000_000_000 + (index * 2 + part) * 60_000).toISOString(),
  })));
  const rows: Record<string, string | number>[] = [];
  for (const mode of ["newest", "summary", "everything"]) {
    const title = `Member list ${mode}`;
    const chat = { source_id: mode, title, created_at: messages[0].created_at, updated_at: messages.at(-1)!.created_at, messages, omitted: { other_versions: 0, tool_steps: 0, other: 0 } };
    await command(page, "put_chat_import_part", { part: { import_id: `long-${mode}`, index: 0, text: JSON.stringify([chat]) } });
    await command(page, "finish_chat_import", { request: { import_id: `long-${mode}`, source: "claude", file_name: "long.zip", identity_id: null } });
    const thread = (await command<{ id: string; title: string }[]>(page, "list_chat_threads")).find((candidate) => candidate.title === title)!;
    await command(page, "change_chat_history", { threadId: thread.id, change: { kind: "set-mode", mode } });
    await page.reload();
    await page.getByRole("button", { name: "All chats" }).click();
    await page.getByRole("button", { name: new RegExp(title) }).first().click();
    await expect(answers(page)).toHaveCount(turns.length);
    const before = await usage(page);
    const started = Date.now();
    const wrong: string[] = [];
    for (const [index, [question, expected]] of QUESTIONS.entries()) {
      await send(page, `${question} Answer in one short sentence. If you do not know, say so.`);
      await until(page, () => expect(answers(page)).toHaveCount(turns.length + index + 1, { timeout: 100 }));
      await expect(cancel(page)).toBeHidden({ timeout: slow });
      const answer = (await answers(page).last().locator(".text").innerText()).trim();
      console.log(`${mode} | ${question} | ${answer.slice(0, 160)}`);
      if (!expected.test(answer)) wrong.push(question);
    }
    const after = await usage(page);
    const stored = await command<{ history?: { summary?: { text: string }; problem?: string } }>(page, "get_chat_thread", { threadId: thread.id });
    if (stored.history?.summary) console.log(stored.history.summary.text);
    if (stored.history?.problem) console.log(`problem: ${stored.history.problem}`);
    rows.push({ mode, "facts known": `${QUESTIONS.length - wrong.length} of ${QUESTIONS.length}`, "model calls": after.calls - before.calls, "tokens in": after.input - before.input, "tokens out": after.output - before.output, seconds: Math.round((Date.now() - started) / 1000) });
    console.table(rows);
  }
  await info.attach("results.json", { body: JSON.stringify(rows, null, 2), contentType: "application/json" });
});

/** Tokens as the model server counted them, from the records of all calls. */
async function usage(page: Parameters<typeof command>[0]) {
  const artifacts = await command<{ kind: string; content: { usage?: { prompt_tokens?: number; completion_tokens?: number } } }[]>(page, "list_artifacts");
  const calls = artifacts.flatMap(({ content }) => content?.usage ?? []);
  const sum = (name: "prompt_tokens" | "completion_tokens") => calls.reduce((total, call) => total + (call[name] ?? 0), 0);
  return { calls: calls.length, input: sum("prompt_tokens"), output: sum("completion_tokens") };
}
