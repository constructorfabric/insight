export const CONNECTORS_BASE =
  (import.meta.env.VITE_CONNECTORS_BASE as string | undefined) ??
  "/api/connectors/v1";

export class ConnectorsApiError extends Error {
  status: number;
  body: unknown;

  constructor(status: number, body: unknown) {
    super(`Connectors API ${status}`);
    this.name = "ConnectorsApiError";
    this.status = status;
    this.body = body;
  }
}

export function isScheduleBusy(error: unknown): boolean {
  if (!(error instanceof ConnectorsApiError) || error.status !== 503)
    return false;
  const body = error.body as { context?: { reason?: string } } | null;
  return body?.context?.reason === "INSTANCE_BUSY";
}

export function refusalSentence(error: unknown): string | null {
  if (!(error instanceof ConnectorsApiError)) return null;
  const detail = (error.body as { detail?: unknown } | null)?.detail;
  return typeof detail === "string" && detail !== "" ? detail : null;
}
