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

export const isNotFound = (error: unknown) =>
  error instanceof ConnectorsApiError && error.status === 404;

function hasReason(error: unknown, reason: string): boolean {
  if (!(error instanceof ConnectorsApiError) || error.status !== 503)
    return false;
  const body = error.body as { context?: { reason?: string } } | null;
  return body?.context?.reason === reason;
}

export const isScheduleBusy = (error: unknown) =>
  hasReason(error, "INSTANCE_BUSY");

export const isClusterRefusal = (error: unknown) =>
  hasReason(error, "CLUSTER_REFUSED");
