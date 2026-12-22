import i18n from "@/i18n";
import { ConnectorsApiError } from "@/api/connectors-client";
import { scheduleTime } from "@/lib/portal/connector-schedule-time";

export function saveError(error: unknown, nextCheck?: string | null): string {
  const body =
    error instanceof ConnectorsApiError
      ? (error.body as { detail?: unknown } | null)
      : null;
  const detail = typeof body?.detail === "string" ? body.detail : "";
  if (detail.startsWith("The request is saved but not applied:"))
    return i18n.t("connectors.save_error.request_not_applied");
  if (detail.includes("Reset requires the deployment schedule annotation"))
    return nextCheck
      ? i18n.t("connectors.save_error.reset_error_at", {
          time: scheduleTime(nextCheck),
        })
      : i18n.t("connectors.save_error.reset_error");
  if (detail.startsWith("The schedule was not changed:"))
    return i18n.t("connectors.save_error.not_changed");
  return i18n.t("connectors.save_error.save_error");
}
