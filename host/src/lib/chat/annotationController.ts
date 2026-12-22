// Chat-side annotation controller for one assistant message: which marking and
// comment actions a selection offers, which ranges the body renders as marks,
// which comment targets a marked span opens, and how the comment editor moves
// between editing, pending and failed. Plain functions over plain values so
// the rules are testable without mounting `ChatMessage`; the component keeps
// only DOM wiring, focus, and delivery to the extension frame.

import type { JsonObject } from "$lib/api";
import {
  rangesContainSelection,
  textCommentEvent,
  type MessageTextMarks,
  type TextMarkComment,
  type TextMarkRange,
  type TextSelectionRange,
} from "$lib/chat/messageAnnotations";
import type { MessagePart } from "$lib/chat/messageParts";

export interface TextAnnotations extends MessageTextMarks {
  appId: string;
  appName: string;
}

export type Annotator = [extensionKey: string, annotation: TextAnnotations];

export interface CommentTarget {
  extensionKey: string;
  appName: string;
  ranges: TextSelectionRange[];
  comment: TextMarkComment | null;
  label: string;
}

export interface CommentEditor extends CommentTarget {
  value: string;
  operationId: string | null;
  error: string | null;
  confirmDelete: boolean;
}

export interface SelectionAction {
  extensionKey: string;
  appName: string;
  label: string;
  targetMarked: boolean;
  deletesComments: boolean;
}

/// One rendered mark range in message-wide plain-text offsets.
export interface RenderedMarkRange extends TextMarkRange {
  interactive?: true;
  sourcePart?: number;
  commentId?: string;
  commentRange?: TextMarkRange;
}

/// A comment write the editor asks the component to hand to the frame.
export interface CommentWrite {
  operationId: string;
  event: JsonObject;
}

export function sortedAnnotators(marks: Record<string, TextAnnotations>): Annotator[] {
  return Object.entries(marks).sort(([left], [right]) => left.localeCompare(right));
}

/// The annotations without one contributor; the same object when it had none,
/// so an unrelated removal does not trigger a re-render.
export function withoutAnnotator(
  marks: Record<string, TextAnnotations>,
  extensionKey: string,
): Record<string, TextAnnotations> {
  if (!(extensionKey in marks)) return marks;
  const next = { ...marks };
  delete next[extensionKey];
  return next;
}

export function messagePartOffsets(parts: MessagePart[]): number[] {
  let offset = 0;
  return parts.map((part) => {
    const start = offset;
    offset += part.plainText.length;
    return start;
  });
}

function sameRanges(left: TextMarkRange[], right: TextMarkRange[]): boolean {
  return left.length === right.length && left.every((range, index) =>
    range.part === right[index].part &&
    range.start === right[index].start &&
    range.end === right[index].end
  );
}

export function selectionMarkActions(
  annotators: Annotator[],
  selected: TextSelectionRange[],
): SelectionAction[] {
  if (selected.length === 0) return [];
  return annotators.map(([extensionKey, annotation]) => {
    const targetMarked = !rangesContainSelection(annotation.ranges, selected);
    return {
      extensionKey,
      appName: annotation.appName,
      label: targetMarked ? annotation.labels.mark : annotation.labels.unmark,
      targetMarked,
      deletesComments: !targetMarked && (annotation.comments ?? []).some((comment) =>
        comment.ranges.some((commentRange) => selected.some((range) =>
          range.part === commentRange.part &&
          range.start < commentRange.end &&
          range.end > commentRange.start
        ))
      ),
    };
  });
}

export function selectionCommentTargets(
  annotators: Annotator[],
  selected: TextSelectionRange[],
): CommentTarget[] {
  if (selected.length === 0) return [];
  return annotators.flatMap(([extensionKey, annotation]) => {
    if (!annotation.comments || !annotation.commentLabels) return [];
    if (!rangesContainSelection(annotation.ranges, selected)) return [];
    const existing = annotation.comments.find((comment) => sameRanges(comment.ranges, selected)) ?? null;
    return [{
      extensionKey,
      appName: annotation.appName,
      ranges: selected,
      comment: existing,
      label: existing ? annotation.commentLabels.edit : annotation.commentLabels.add,
    }];
  });
}

/// Map a message-wide selection onto the canonical parts. Whitespace-only
/// slices are dropped so a drag across a paragraph gap selects nothing extra.
export function selectionRanges(
  parts: MessagePart[],
  offsets: number[],
  selectionStart: number,
  selectionEnd: number,
): TextSelectionRange[] {
  const ranges: TextSelectionRange[] = [];
  for (const part of parts) {
    const partStart = offsets[part.index];
    const start = Math.max(0, Math.min(part.plainText.length, selectionStart - partStart));
    const end = Math.max(start, Math.min(part.plainText.length, selectionEnd - partStart));
    const text = part.plainText.slice(start, end);
    if (end > start && text.trim() !== "") ranges.push({ part: part.index, start, end, text });
  }
  return ranges;
}

/// Plain-text offset of a DOM boundary inside `element`, or `fallback` when
/// the boundary lies outside it (a drag that started or ended elsewhere).
export function textOffset(element: HTMLElement, container: Node, offset: number, fallback: number): number {
  if (!element.contains(container)) return fallback;
  const before = document.createRange();
  before.selectNodeContents(element);
  before.setEnd(container, offset);
  return before.toString().length;
}

function selectionRange(parts: MessagePart[], range: TextMarkRange): TextSelectionRange {
  return {
    ...range,
    text: parts[range.part]?.plainText.slice(range.start, range.end) ?? "",
  };
}

/// Interactive spans for one part: every comment range, plus each marked
/// stretch no comment covers, so either can be activated to open the editor.
function commentActionRanges(
  annotation: TextAnnotations,
  part: number,
  offsets: number[],
): RenderedMarkRange[] {
  if (!annotation.comments || !annotation.commentLabels) return [];
  const comments = annotation.comments.flatMap((comment) =>
    comment.ranges
      .filter((range) => range.part === part)
      .map((range) => ({ comment, range }))
  );
  const actions: RenderedMarkRange[] = comments.map(({ comment, range }) => ({
    part,
    start: offsets[part] + range.start,
    end: offsets[part] + range.end,
    interactive: true,
    sourcePart: part,
    commentId: comment.id,
    commentRange: range,
  }));

  for (const range of annotation.ranges.filter((candidate) => candidate.part === part)) {
    const boundaries = new Set([range.start, range.end]);
    for (const { range: commentRange } of comments) {
      if (commentRange.start < range.end && commentRange.end > range.start) {
        boundaries.add(Math.max(range.start, commentRange.start));
        boundaries.add(Math.min(range.end, commentRange.end));
      }
    }
    const ordered = [...boundaries].sort((left, right) => left - right);
    for (let index = 0; index < ordered.length - 1; index += 1) {
      const start = ordered[index];
      const end = ordered[index + 1];
      if (comments.some(({ range }) => range.start <= start && range.end >= end)) continue;
      actions.push({
        part,
        start: offsets[part] + start,
        end: offsets[part] + end,
        interactive: true,
        sourcePart: part,
        commentRange: { part, start, end },
      });
    }
  }
  return actions;
}

/// Every range the message body renders as a mark, in message-wide offsets.
export function renderedMarkRanges(
  annotators: Annotator[],
  parts: MessagePart[],
  offsets: number[],
): RenderedMarkRange[] {
  return annotators.flatMap(([, annotation]) => [
    ...annotation.ranges.map((range) => ({
      ...range,
      start: offsets[range.part] + range.start,
      end: offsets[range.part] + range.end,
    })),
    ...parts.flatMap((part) => commentActionRanges(annotation, part.index, offsets)),
  ]);
}

/// The logical segment an activated interactive mark stands for, or null when
/// the target is not one (or carries malformed data).
export function markedSegment(
  target: EventTarget | null,
): { mark: HTMLElement; part: number; start: number; end: number } | null {
  if (!(target instanceof HTMLElement)) return null;
  const mark = target.closest<HTMLElement>("mark[data-chat-text-actions]");
  if (!mark) return null;
  const part = Number(mark.dataset.chatTextPart);
  const start = Number(mark.dataset.chatTextLogicalStart ?? mark.dataset.chatTextStart);
  const end = Number(mark.dataset.chatTextLogicalEnd ?? mark.dataset.chatTextEnd);
  if (!Number.isInteger(part) || !Number.isInteger(start) || !Number.isInteger(end)) return null;
  return { mark, part, start, end };
}

/// The rendered interactive mark that now covers `range.start`, used to return
/// focus when the mark that opened the editor was re-rendered away.
export function markCovering(body: HTMLElement, range: TextMarkRange): HTMLElement | null {
  const part = body.querySelector<HTMLElement>(`[data-message-part="${range.part}"]`);
  return [...(part?.querySelectorAll<HTMLElement>("mark[data-chat-text-actions]") ?? [])]
    .find((mark) =>
      Number(mark.dataset.chatTextLogicalStart ?? mark.dataset.chatTextStart) <= range.start &&
      Number(mark.dataset.chatTextLogicalEnd ?? mark.dataset.chatTextEnd) >= range.start
    ) ?? null;
}

/// Comment targets for an activated marked segment: one per contributor that
/// marks the whole segment and accepts comments, editing the comment that
/// already covers it if any.
export function commentTargetsForSegment(
  annotators: Annotator[],
  parts: MessagePart[],
  part: number,
  start: number,
  end: number,
): CommentTarget[] {
  return annotators.flatMap(([extensionKey, annotation]) => {
    if (!annotation.comments || !annotation.commentLabels) return [];
    const existing = annotation.comments.find((comment) =>
      comment.ranges.some((range) =>
        range.part === part && range.start <= start && range.end >= end
      )
    ) ?? null;
    const marked = annotation.ranges.some((candidate) =>
      candidate.part === part && candidate.start <= start && candidate.end >= end
    );
    if (!marked) return [];
    return [{
      extensionKey,
      appName: annotation.appName,
      ranges: existing
        ? existing.ranges.map((range) => selectionRange(parts, range))
        : [selectionRange(parts, { part, start, end })],
      comment: existing,
      label: existing ? annotation.commentLabels.edit : annotation.commentLabels.add,
    }];
  });
}

export function commentEditorFor(target: CommentTarget): CommentEditor {
  return {
    ...target,
    value: target.comment?.text ?? "",
    operationId: null,
    error: null,
    confirmDelete: false,
  };
}

/// Save the editor's comment. A pending editor is left untouched; an empty
/// comment stays open with an error instead of producing a write.
export function commentSaveRequest(
  editor: CommentEditor,
  newId: () => string,
): { editor: CommentEditor; write: CommentWrite | null } {
  if (editor.operationId) return { editor, write: null };
  const text = editor.value.trim();
  if (text === "") {
    return { editor: { ...editor, error: "Enter a comment before saving." }, write: null };
  }
  const operationId = newId();
  const commentId = editor.comment?.id ?? newId();
  return {
    editor: { ...editor, value: text, operationId, error: null, confirmDelete: false },
    write: { operationId, event: textCommentEvent(operationId, "upsert", commentId, editor.ranges, text) },
  };
}

/// Delete the editor's existing comment. The first request only asks for
/// confirmation; a new or pending comment has nothing to delete.
export function commentDeleteRequest(
  editor: CommentEditor,
  newId: () => string,
): { editor: CommentEditor; write: CommentWrite | null } {
  const comment = editor.comment;
  if (!comment || editor.operationId) return { editor, write: null };
  if (!editor.confirmDelete) return { editor: { ...editor, confirmDelete: true }, write: null };
  const operationId = newId();
  return {
    editor: { ...editor, operationId, error: null },
    write: { operationId, event: textCommentEvent(operationId, "delete", comment.id, editor.ranges) },
  };
}

/// Return a pending editor to editing with `reason`; an idle editor is kept.
export function failComment(editor: CommentEditor, reason: string): CommentEditor {
  if (!editor.operationId) return editor;
  return { ...editor, operationId: null, error: reason };
}

/// What the app's newest state says about this editor's pending write: done,
/// failed with a reason, or nothing yet (including a reply for another write).
export function commentWriteResult(
  editor: CommentEditor | null,
  extensionKey: string,
  marks: MessageTextMarks,
): { status: "completed" } | { status: "failed"; reason: string } | null {
  const operation = marks.commentOperation;
  if (
    editor?.extensionKey !== extensionKey ||
    !editor.operationId ||
    operation?.id !== editor.operationId
  ) return null;
  if (operation.status === "completed") return { status: "completed" };
  if (operation.status === "failed") {
    return { status: "failed", reason: operation.error ?? "Could not save the comment." };
  }
  return null;
}
