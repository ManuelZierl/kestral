import type { CommandErrorCode } from "./hostContract";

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

/// Codes the client itself assigns: `fetch` reports a failed connection only as
/// browser-specific text.
type ClientErrorCode = "host_unreachable";

/// Branch on the code, never on the message. Host codes come from Rust.
export function hasErrorCode(
  error: unknown,
  code: CommandErrorCode | ClientErrorCode,
): error is CommandError {
  return error instanceof CommandError && error.code === code;
}

export function isKernelBusy(error: unknown): boolean {
  return hasErrorCode(error, "kernel_busy") && error.retryable;
}

/// The host gave no answer: the network, the proxy or the page was
/// interrupted. The command may still be running, so a caller must ask the
/// host for the outcome instead of treating this as a refusal.
export class HostUnreachableError extends Error {}

/// Pairing failed after the host had accepted the one-time code, which is
/// therefore used up. `cause` says what went wrong.
export class PairingCodeUsedError extends Error {
  constructor(cause: unknown) {
    super("The pairing code is used up", { cause });
  }
}
