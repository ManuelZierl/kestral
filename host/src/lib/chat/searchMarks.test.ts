import { expect, it } from "vitest";
import { markWords } from "./searchMarks";

it("finds the first place of the words in a drawn message", () => {
  document.body.innerHTML = "<p>The <strong>Straße</strong> is long. A bridge</p><p>and STRASSE</p>";
  const place = markWords(document.body, ["bridge", "straße"])!;
  expect(place.toString()).toBe("Straße");
  expect(markWords(document.body, ["is long. a"])!.toString()).toBe("is long. A");
  expect(markWords(document.body, ["missing"])).toBeNull();
});
