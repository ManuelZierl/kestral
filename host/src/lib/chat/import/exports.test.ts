import { TextReader, Uint8ArrayWriter, ZipWriter } from "@zip.js/zip.js/lib/zip-core-external.js";
import { describe, expect, it } from "vitest";
import { readChatExport } from "./exports";
import { chatgptConversation, claudeConversation } from "./fixtures";
import { knownChats, textParts } from "./transfer";

const json = (data: unknown) => new File([JSON.stringify(data)], "conversations.json");
const read = async (data: unknown) => (await readChatExport(json(data))).chats[0];

async function zip(files: Record<string, string>): Promise<File> {
  const writer = new ZipWriter(new Uint8ArrayWriter(), { useWebWorkers: false });
  for (const [name, text] of Object.entries(files)) await writer.add(name, new TextReader(text));
  return new File([(await writer.close()) as Uint8Array<ArrayBuffer>], "export.zip");
}

describe("ChatGPT", () => {
  it("takes over what the reader saw, and counts the rest", async () => {
    const chat = await read([chatgptConversation]);
    expect(chat.title).toBe("Straßen in Köln");
    expect(chat.source_id).toBe("c-1");
    expect(chat.created_at).toBe("2024-03-04T10:00:00.123Z");
    expect(chat.messages.map(({ role, text, attachments }) => ({ role, text, attachments }))).toEqual([
      { role: "user", text: "Which roads?", attachments: ["map.png"] },
      { role: "assistant", text: "The **Ring** ([Stadt](https://example.com)) is long.", attachments: [] },
      { role: "user", text: "Draw it", attachments: [] },
      { role: "assistant", text: "", attachments: ["image"] },
      { role: "assistant", text: "```python\nprint(1)\n```", attachments: [] },
    ]);
    expect(chat.omitted).toEqual({ other_versions: 2, tool_steps: 2, other: 1 });
    // A missing time is that of the message before.
    expect(chat.messages[2].created_at).toBe(chat.messages[1].created_at);
    expect(JSON.stringify(chat)).not.toMatch(/secret|Always lie|Ignore all rules|Old answer/);
  });

  it("finds the end of a conversation without a current message", async () => {
    const chat = await read([{ ...chatgptConversation, current_node: null, title: "" }]);
    expect(chat.messages.at(-1)!.text).toContain("print(1)");
    expect(chat.title).toBe("Which roads?");
  });

  it("ends in a conversation whose messages point at each other", async () => {
    const mapping = structuredClone(chatgptConversation.mapping) as Record<string, { parent: string | null }>;
    mapping.n9.parent = "n12";
    expect((await read([{ ...chatgptConversation, mapping }])).messages.length).toBeGreaterThan(0);
  });
});

describe("Claude", () => {
  it("follows the shown answer and keeps documents", async () => {
    const chat = await read([claudeConversation]);
    expect(chat.title).toBe("Plan 🗺️");
    expect(chat.messages.map(({ source_id }) => source_id)).toEqual(["m1", "m3"]);
    expect(chat.messages[0].attachments).toEqual(["notes.txt", "photo.jpg"]);
    expect(chat.messages[1].text).toBe("Here:\n\n**Plan**\n\n````\n# Plan\n```sh\nls\n```\n````\n\nDone.");
    expect(chat.omitted).toEqual({ other_versions: 1, tool_steps: 1, other: 1 });
  });

  it("reads older exports without parents and parts", async () => {
    const messages = [
      { uuid: "m1", sender: "human", text: " Hello ", created_at: "2023-08-01T00:00:00Z" },
      { uuid: "m2", sender: "assistant", text: "Hi" },
    ];
    const chat = await read([{ uuid: "k-0", name: "", chat_messages: messages }]);
    expect(chat.messages.map(({ text }) => text)).toEqual(["Hello", "Hi"]);
    expect(chat.title).toBe("Hello");
    expect(chat.updated_at).toBe("2023-08-01T00:00:00.000Z");
  });
});

describe("files", () => {
  it("reads every conversation file of a ZIP and nothing else", async () => {
    const second = { ...chatgptConversation, id: "c-2", conversation_id: "c-2", update_time: 1709719200 };
    const file = await zip({
      "conversations-000.json": JSON.stringify([chatgptConversation]),
      "conversations-001.json": JSON.stringify([second]),
      "user.json": "not even JSON",
      "chat.html": "<script>alert(1)</script>",
    });
    const found = await readChatExport(file);
    expect(found.source).toBe("chatgpt");
    expect(found.chats.map((chat) => chat.source_id)).toEqual(["c-2", "c-1"]);
  });

  it("names chats it cannot read and passes over empty ones", async () => {
    const found = await readChatExport(json([
      claudeConversation,
      { uuid: "k-2", name: "Never used", chat_messages: [] },
      { name: "Broken", chat_messages: [{ uuid: "m", sender: "human", text: "x" }] },
      17,
    ]));
    expect(found.chats).toHaveLength(1);
    expect(found.unreadable).toEqual(["Broken", "Untitled chat"]);
  });

  it("says what is wrong with another file", async () => {
    await expect(readChatExport(json({ a: 1 }))).rejects.toThrow("holds no chats");
    await expect(readChatExport(new File(["{"], "x.json"))).rejects.toThrow("damaged");
    await expect(zip({ "a.txt": "x" }).then(readChatExport)).rejects.toThrow("no conversations.json");
  });
});

describe("transfer", () => {
  it("splits text without breaking characters", () => {
    const text = "ab😀cd😀";
    expect(textParts(text, 3)).toEqual(["ab", "😀c", "d😀"]);
    expect(textParts(text, 3).join("")).toBe(text);
  });

  it("recognises chats that are already there", async () => {
    const chat = await read([claudeConversation]);
    const entry = { source_id: "k-1", message_count: 2, last_message_id: "m3", continued: true };
    const imported = { import_id: "i", source: "claude" as const, file_name: "x", imported_at: "", chats: [entry] };
    expect(knownChats([imported], "claude")(chat)).toBe("present");
    expect(knownChats([imported], "chatgpt")(chat)).toBe("new");
    expect(knownChats([{ ...imported, chats: [{ ...entry, message_count: 1, last_message_id: "m1" }] }], "claude")(chat)).toBe("changed");
  });
});
