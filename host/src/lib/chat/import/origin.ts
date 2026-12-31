import type { ChatImportOmissions, ChatImportSource } from "$lib/api";
import { counted } from "$lib/plural";

export const SOURCE_NAMES: Record<ChatImportSource, string> = { chatgpt: "ChatGPT", claude: "Claude" };

/** What an import left behind, as a list for a sentence. Empty if nothing. */
export function omissionText(omitted: ChatImportOmissions, files = 0): string {
  return [
    omitted.other_versions > 0 && `${counted(omitted.other_versions, "message")} from other versions of an answer or question`,
    omitted.tool_steps > 0 && counted(omitted.tool_steps, "tool step"),
    omitted.other > 0 && `${counted(omitted.other, "other part")} such as instructions and reasoning`,
    files > 0 && `the content of ${counted(files, "file")}`,
  ].filter(Boolean).join(", ");
}
