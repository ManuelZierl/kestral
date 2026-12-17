import { afterEach, expect, it } from "vitest";
import { get } from "svelte/store";
import { bindWorkspaceStorage, endWorkspaceSession } from "./workspace";
import { bindDraftSession, configureTabDrafts, endDraftSession, keepTabDrafts, recoverText, rememberText } from "./tabDrafts";

afterEach(() => {
  endDraftSession();
  endWorkspaceSession();
  sessionStorage.clear();
});

it("restores only opted-in unsent text for the same login, host, profile and thread", () => {
  bindWorkspaceStorage("https://a.example", "one");
  bindDraftSession("login");
  rememberText("thread", "private");
  expect(sessionStorage.length).toBe(0);
  const draft = { text: "private", contributions: [{ body: "secret attachment" }] };
  configureTabDrafts(true, new Map([["thread", draft]]));
  expect(JSON.stringify(sessionStorage)).not.toContain("secret attachment");
  bindDraftSession("login");
  expect(recoverText("thread")).toBe("private");
  expect(recoverText("other")).toBeUndefined();
  bindWorkspaceStorage("https://b.example", "one");
  expect(recoverText("thread")).toBeUndefined();
  bindWorkspaceStorage("https://a.example", "two");
  expect(recoverText("thread")).toBeUndefined();
  bindWorkspaceStorage("https://a.example", "one");
  bindDraftSession("new login");
  expect(get(keepTabDrafts)).toBe(false);
  expect(sessionStorage.length).toBe(0);
});

it("clears saved text on submit, opt-out and logout", () => {
  bindWorkspaceStorage("https://a.example", "one");
  bindDraftSession("login");
  configureTabDrafts(true, new Map());
  rememberText("thread", "first");
  rememberText("thread", "");
  bindDraftSession("login");
  expect(recoverText("thread")).toBeUndefined();
  rememberText("thread", "second");
  configureTabDrafts(false, new Map());
  expect(sessionStorage.length).toBe(0);
  configureTabDrafts(true, new Map([["thread", { text: "third" }]]));
  endDraftSession();
  expect(sessionStorage.length).toBe(0);
});
