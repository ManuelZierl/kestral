import { describe, expect, it } from "vitest";

import {
  commentTargetsForSegment,
  commentWriteResult,
  commentDeleteRequest,
  failComment,
  markCovering,
  markedSegment,
  commentEditorFor,
  messagePartOffsets,
  renderedMarkRanges,
  commentSaveRequest,
  selectionMarkActions,
  selectionCommentTargets,
  selectionRanges,
  sortedAnnotators,
  textOffset,
  withoutAnnotator,
  type Annotator,
  type TextAnnotations,
} from "./annotationController";
import { TEXT_ANNOTATION_CONTRACT, TEXT_COMMENT_KIND, type MessageTextMarks } from "./messageAnnotations";
import { splitMessageParts } from "./messageParts";

const parts = splitMessageParts("First paragraph.\n\nSecond paragraph.");
const offsets = messagePartOffsets(parts);

function annotation(overrides: Partial<TextAnnotations> = {}): TextAnnotations {
  return {
    groups: [],
    ranges: [{ part: 1, start: 0, end: 6 }],
    labels: { mark: "Mark", unmark: "Unmark" },
    comments: [],
    commentLabels: { add: "Add comment", edit: "Edit comment" },
    commentOperation: null,
    stateRevision: 1,
    observeReadingOpportunity: false,
    readingOpportunity: null,
    appId: "org.example.reading",
    appName: "Reading",
    ...overrides,
  };
}

const ids = (...values: string[]) => () => values.shift()!;

describe("annotation selection", () => {
  it("maps a message-wide selection onto parts and drops whitespace-only slices", () => {
    expect(offsets).toEqual([0, 16]);
    expect(selectionRanges(parts, offsets, 6, 22)).toEqual([
      { part: 0, start: 6, end: 16, text: "paragraph." },
      { part: 1, start: 0, end: 6, text: "Second" },
    ]);
    expect(selectionRanges(parts, offsets, 16, 16)).toEqual([]);
  });

  it("measures a DOM boundary as plain-text offset and falls back outside the body", () => {
    const body = document.createElement("div");
    body.innerHTML = "<p>Alpha</p><p><b>be</b>ta</p>";
    const beta = body.querySelector("b")!.firstChild!;
    expect(textOffset(body, beta, 1, -1)).toBe(6);
    expect(textOffset(body, document.createTextNode("x"), 0, -1)).toBe(-1);
  });

  it("offers mark or unmark per contributor and warns about attached comments", () => {
    const annotators: Annotator[] = [["b/key", annotation({
      appName: "B",
      comments: [{ id: "c1", ranges: [{ part: 1, start: 0, end: 6 }], text: "Note" }],
    })], ["a/key", annotation({ appName: "A", ranges: [] })]];
    const selected = [{ part: 1, start: 0, end: 6, text: "Second" }];
    expect(selectionMarkActions(sortedAnnotators(Object.fromEntries(annotators)), selected)).toEqual([
      { extensionKey: "a/key", appName: "A", label: "Mark", targetMarked: true, deletesComments: false },
      { extensionKey: "b/key", appName: "B", label: "Unmark", targetMarked: false, deletesComments: true },
    ]);
    expect(selectionMarkActions(annotators, [])).toEqual([]);
  });

  it("offers comment targets only on fully marked selections, editing an exact match", () => {
    const comment = { id: "c1", ranges: [{ part: 1, start: 0, end: 6 }], text: "Note" };
    const annotators: Annotator[] = [
      ["a", annotation({ comments: [comment] })],
      ["b", annotation({ comments: null, commentLabels: null })],
    ];
    const selected = [{ part: 1, start: 0, end: 6, text: "Second" }];
    expect(selectionCommentTargets(annotators, selected)).toEqual([
      { extensionKey: "a", appName: "Reading", ranges: selected, comment, label: "Edit comment" },
    ]);
    expect(selectionCommentTargets(annotators, [{ part: 0, start: 0, end: 5, text: "First" }])).toEqual([]);
  });

  it("removes a contributor without replacing unrelated state", () => {
    const marks = { a: annotation() };
    expect(withoutAnnotator(marks, "missing")).toBe(marks);
    expect(withoutAnnotator(marks, "a")).toEqual({});
  });
});

describe("annotation rendering and targets", () => {
  it("renders marks plus comment and uncommented interactive spans in message offsets", () => {
    const annotators: Annotator[] = [["a", annotation({
      ranges: [{ part: 1, start: 0, end: 16 }],
      comments: [{ id: "c1", ranges: [{ part: 1, start: 0, end: 6 }], text: "Note" }],
    })]];
    expect(renderedMarkRanges(annotators, parts, offsets)).toEqual([
      { part: 1, start: 16, end: 32 },
      {
        part: 1, start: 16, end: 22, interactive: true, sourcePart: 1, commentId: "c1",
        commentRange: { part: 1, start: 0, end: 6 },
      },
      {
        part: 1, start: 22, end: 32, interactive: true, sourcePart: 1,
        commentRange: { part: 1, start: 6, end: 16 },
      },
    ]);
  });

  it("opens the covering comment or a new one for an activated marked segment", () => {
    const comment = { id: "c1", ranges: [{ part: 1, start: 0, end: 6 }], text: "Note" };
    const annotators: Annotator[] = [["a", annotation({ ranges: [{ part: 1, start: 0, end: 16 }], comments: [comment] })]];
    expect(commentTargetsForSegment(annotators, parts, 1, 0, 6)).toEqual([{
      extensionKey: "a", appName: "Reading", comment, label: "Edit comment",
      ranges: [{ part: 1, start: 0, end: 6, text: "Second" }],
    }]);
    expect(commentTargetsForSegment(annotators, parts, 1, 7, 16)[0]).toMatchObject({
      comment: null, label: "Add comment", ranges: [{ part: 1, start: 7, end: 16, text: "paragraph" }],
    });
    expect(commentTargetsForSegment(annotators, parts, 0, 0, 5)).toEqual([]);
  });

  it("reads activated marks and finds a replacement mark for focus", () => {
    const body = document.createElement("div");
    body.innerHTML = `<p data-message-part="1"><mark data-chat-text-actions data-chat-text-part="1"
      data-chat-text-start="16" data-chat-text-end="22" data-chat-text-logical-start="0"
      data-chat-text-logical-end="6"><b>Sec</b>ond</mark></p><mark data-chat-text-part="x"></mark>`;
    const mark = body.querySelector<HTMLElement>("mark[data-chat-text-actions]")!;
    expect(markedSegment(body.querySelector("b"))).toEqual({ mark, part: 1, start: 0, end: 6 });
    expect(markedSegment(body.lastElementChild)).toBeNull();
    expect(markedSegment(null)).toBeNull();
    expect(markCovering(body, { part: 1, start: 3, end: 4 })).toBe(mark);
    expect(markCovering(body, { part: 0, start: 0, end: 1 })).toBeNull();
  });
});

describe("comment editor", () => {
  const ranges = [{ part: 1, start: 0, end: 6, text: "Second" }];
  const target = { extensionKey: "a", appName: "Reading", ranges, comment: null, label: "Add comment" };

  function marks(operation: MessageTextMarks["commentOperation"]): MessageTextMarks {
    return { ...annotation(), commentOperation: operation };
  }

  it("requires text, then saves once and stays pending", () => {
    const editor = commentEditorFor(target);
    expect(commentSaveRequest(editor, ids()).editor.error).toBe("Enter a comment before saving.");
    const saved = commentSaveRequest({ ...editor, value: "  Note " }, ids("op-1", "comment-1"));
    expect(saved.editor).toMatchObject({ value: "Note", operationId: "op-1", error: null });
    expect(saved.write).toEqual({
      operationId: "op-1",
      event: {
        kind: TEXT_COMMENT_KIND, contract: TEXT_ANNOTATION_CONTRACT, operation_id: "op-1",
        action: "upsert", comment_id: "comment-1", ranges, text: "Note",
      },
    });
    expect(commentSaveRequest(saved.editor, ids("op-2"))).toEqual({ editor: saved.editor, write: null });
  });

  it("confirms before deleting an existing comment", () => {
    const comment = { id: "c1", ranges: [{ part: 1, start: 0, end: 6 }], text: "Note" };
    const editor = commentEditorFor({ ...target, comment });
    expect(editor.value).toBe("Note");
    expect(commentDeleteRequest(commentEditorFor(target), ids()).write).toBeNull();
    const asked = commentDeleteRequest(editor, ids());
    expect(asked).toEqual({ editor: { ...editor, confirmDelete: true }, write: null });
    const deleted = commentDeleteRequest(asked.editor, ids("op-1"));
    expect(deleted.editor.operationId).toBe("op-1");
    expect(deleted.write?.event).toMatchObject({ action: "delete", comment_id: "c1" });
  });

  it("resolves only this editor's write from app state and fails back to editing", () => {
    const pending = { ...commentEditorFor(target), operationId: "op-1" };
    expect(commentWriteResult(pending, "a", marks({ id: "op-1", status: "completed", error: null })))
      .toEqual({ status: "completed" });
    expect(commentWriteResult(pending, "a", marks({ id: "op-1", status: "failed", error: null })))
      .toEqual({ status: "failed", reason: "Could not save the comment." });
    expect(commentWriteResult(pending, "a", marks({ id: "op-1", status: "pending", error: null }))).toBeNull();
    expect(commentWriteResult(pending, "a", marks({ id: "op-2", status: "completed", error: null }))).toBeNull();
    expect(commentWriteResult(pending, "b", marks({ id: "op-1", status: "completed", error: null }))).toBeNull();
    expect(commentWriteResult(null, "a", marks({ id: "op-1", status: "completed", error: null }))).toBeNull();
    expect(failComment(pending, "Gone")).toMatchObject({ operationId: null, error: "Gone" });
    const idle = commentEditorFor(target);
    expect(failComment(idle, "Gone")).toBe(idle);
  });
});
