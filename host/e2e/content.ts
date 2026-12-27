const token = "x".repeat(600);

/** Content that breaks careless layouts: long words, code, links and tables. */
export const longReply = [
  "Here is a long answer.",
  "",
  "```ts",
  `const token = "${token}";`,
  ...Array.from({ length: 40 }, (_, line) => `console.log("line ${line}");`),
  "```",
  "",
  `An unbroken word: ${token}`,
  "",
  `[A link](https://example.com/${token}) and \`${token}\``,
  "",
  "| Column A | Column B | Column C | Column D | Column E |",
  "| --- | --- | --- | --- | --- |",
  "| some longer cell | another longer cell | a third longer cell | a fourth longer cell | a fifth |",
].join("\n");
