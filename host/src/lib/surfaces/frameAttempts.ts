export function frameAttempts() {
  let version = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  function invalidate() {
    version++;
    if (timer !== null) clearTimeout(timer);
    timer = null;
  }
  return {
    invalidate,
    begin() {
      invalidate();
      const attempt = version;
      const stale = () => attempt !== version;
      return {
        stale,
        retry(delay: number, start: () => void) {
          if (stale() || timer !== null) return;
          timer = setTimeout(() => {
            timer = null;
            if (!stale()) start();
          }, delay);
        },
      };
    },
  };
}
