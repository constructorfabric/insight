import i18n from "@/i18n";
import { ConnectorsApiError } from "@/api/connectors-client";
import { scheduleObservationTime } from "@/lib/portal/connector-schedule-time";

export function saveError(error: unknown, nextCheck?: string | null): string {
  const body =
    error instanceof ConnectorsApiError
      ? (error.body as { detail?: unknown } | null)
      : null;
  const detail = typeof body?.detail === "string" ? body.detail : "";
  if (detail.startsWith("The schedule is saved but not in use yet"))
    return i18n.t("connectors.save_error.request_not_applied");
  if (detail.startsWith("The default schedule is not known yet"))
    return nextCheck
      ? i18n.t("connectors.save_error.reset_error_at", {
          time: scheduleObservationTime(nextCheck),
        })
      : i18n.t("connectors.save_error.reset_error");
  if (detail.startsWith("The schedule did not change"))
    return i18n.t("connectors.save_error.not_changed");
  return detail || i18n.t("connectors.save_error.save_error");
}
