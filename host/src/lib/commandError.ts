export class CommandError extends Error {
  constructor(readonly code: string, message: string, readonly retryable: boolean) {
    super(message);
  }
}

export function decodeCommandError(value: unknown): unknown {
  if (typeof value !== "object" || value === null) return value;
  const { code, message, retryable } = value as Record<string, unknown>;
  return typeof code === "string" && typeof message === "string" && typeof retryable === "boolean"
    ? new CommandError(code, message, retryable)
    : value;
}

export function isKernelBusy(error: unknown): boolean {
  return error instanceof CommandError && error.code === "kernel_busy" && error.retryable;
}

/// The host gave no answer: the network, the proxy or the page was
/// interrupted. The command may still be running, so a caller must ask the
/// host for the outcome instead of treating this as a refusal.
export class HostUnreachableError extends Error {}
