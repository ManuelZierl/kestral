import { writable } from "svelte/store";
import { workspaceSession } from "./workspace";
import { listTrustedNotices, type TrustedNoticeRecord } from "$lib/api";

export const trustedNotices = writable<TrustedNoticeRecord[]>([]);

export async function refreshTrustedNotices() {
  const session = workspaceSession();
  const notices = await listTrustedNotices();
  if (session === workspaceSession()) trustedNotices.set(notices);
}

export function appendTrustedNotice(record: TrustedNoticeRecord) {
  trustedNotices.update((current) => {
    if (current.some((existing) => existing.sequence === record.sequence)) {
      return current;
    }
    return [record, ...current];
  });
}
