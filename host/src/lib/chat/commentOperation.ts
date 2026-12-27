export function commentOperation(fail: (reason: string) => void) {
  let pending: { key: string; id: string; app: string; timer: ReturnType<typeof setTimeout> } | null = null;

  function clear() {
    if (pending) clearTimeout(pending.timer);
    pending = null;
  }

  function reject(reason: string) {
    clear();
    fail(reason);
  }

  return {
    clear,
    begin(key: string, id: string, app: string, deliver: () => boolean) {
      clear();
      const timer = setTimeout(() => {
        reject(`${app} did not respond. Your comment was not saved.`);
      }, 15_000);
      pending = { key, id, app, timer };
      if (!deliver()) reject(`${app} isn’t available right now. Your comment was not saved.`);
    },
    matches(key: string, id: string) {
      return pending?.key === key && pending.id === id;
    },
    removed(key: string) {
      if (pending?.key === key) {
        reject(`${pending.app} is no longer available. Your comment was not saved.`);
      }
    },
  };
}
