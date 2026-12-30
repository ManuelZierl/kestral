/**
 * Named identities, routine event feeds and the sender of routine notifications are principals of the kernel, not
 * apps a person installed, so app lists and counts leave them out.
 */
export function isInternalPrincipal(appId: string): boolean {
  return appId.startsWith("identity.") || appId.startsWith("routines.");
}
