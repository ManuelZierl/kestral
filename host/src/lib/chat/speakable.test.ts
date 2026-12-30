import { describe, expect, it } from "vitest";
import { speakable } from "./speakable";

const say = (markdown: string) => speakable(markdown).parts.join(" ");

describe("speakable", () => {
  it("speaks the words and not the marks", () => {
    expect(say("# Hafen 🚢\n\nDer **neue** Kai ist `offen`.\n\n- Eins\n- Zwei: [Bericht](https://example.com/a/b?c=d)")).toBe(
      "Hafen. Der neue Kai ist offen. Eins. Zwei: Bericht.",
    );
    expect(say("It is open [src:0123456789abcdef].")).toBe("It is open.");
    expect(say("See https://example.com/very/long?path=1 for more.")).toBe("See example.com for more.");
  });

  it("reads tables by row and leaves code out", () => {
    const { parts, without } = speakable("| Quay | Tonnes |\n|---|---|\n| North | 702 |\n\n```js\nlet a = 1;\n```\n\nDone.");
    expect(parts.join(" ")).toBe("Quay, Tonnes. North, 702. Done.");
    expect(without).toBe("Code");
    expect(speakable("```\nonly code\n```").parts).toEqual([]);
    expect(speakable("---\n\n***").parts).toEqual([]);
  });

  it("reads short formulas in a sentence and leaves the others out", () => {
    const { parts, without } = speakable("Here $E = mc^2$ holds:\n\n$$\n\\frac{a}{b}\n$$\n\nand \\(\\alpha\\) too.");
    expect(parts.join(" ")).toBe("Here E = mc^2 holds: and alpha too.");
    expect(without).toBe("Formulas");
  });

  it("starts with a short part and never exceeds the limit", () => {
    const long = Array.from({ length: 200 }, (_, index) => `Satz Nummer ${index} erzählt vom Hafen und den Schiffen.`).join(" ");
    const { parts, sample } = speakable(long);
    expect(parts[0].length).toBeLessThanOrEqual(160);
    expect(parts.every((part) => part.length <= 400)).toBe(true);
    expect(parts.join(" ")).toBe(long);
    expect(sample.length).toBe(1500);
  });

  it("cuts an endless sentence between words, or anywhere when there are none", () => {
    const words = "und noch ein Wort ".repeat(100).trim();
    expect(say(words)).toBe(`${words}.`);
    expect(speakable(words).parts.every((part) => part.length <= 400)).toBe(true);
    expect(speakable("x".repeat(1000)).parts.map((part) => part.length)).toEqual([400, 400, 201]);
  });
});
