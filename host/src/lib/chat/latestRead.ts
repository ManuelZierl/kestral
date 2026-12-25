// Serialize reads against the nonblocking host. Multiple invalidations during
// one read request a single follow-up; stale continuations must not publish.
export function latestRead(read: (current: () => boolean) => Promise<void>) {
  let version = 0;
  let requested = false;
  let running: Promise<void> | null = null;

  async function drain() {
    try {
      while (requested) {
        requested = false;
        const started = version;
        await read(() => started === version);
      }
    } finally {
      running = null;
    }
  }

  return {
    load() {
      version++;
      requested = true;
      return running ??= Promise.resolve().then(drain);
    },
    invalidate() {
      version++;
      requested = false;
    },
  };
}

// Latest-wins token for concurrent requests that must not wait for each
// other (a thread switch must not queue behind a slow stale preview). Each
// `begin` supersedes every earlier request; only the newest may publish.
export function latestRequest() {
  let version = 0;
  return {
    begin() {
      const started = ++version;
      return () => started === version;
    },
    invalidate() {
      version++;
    },
  };
}
