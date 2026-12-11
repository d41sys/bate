/** Whether the window and the service report different non-empty versions. */
export function versionMismatch(
  windowVersion: string | null | undefined,
  serviceVersion: string | null | undefined,
): boolean {
  const win = windowVersion?.trim() ?? "";
  const svc = serviceVersion?.trim() ?? "";
  return win.length > 0 && svc.length > 0 && win !== svc;
}

/** A short notice shown when the window and the service are not on the same version. */
export function mismatchMessage(windowVersion: string, serviceVersion: string): string {
  const win = windowVersion.trim();
  const svc = serviceVersion.trim();
  return `This window (${win}) and the service (${svc}) are on different versions. Restart Bate so they match.`;
}
