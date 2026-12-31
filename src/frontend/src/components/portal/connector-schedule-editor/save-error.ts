import i18n from "@/i18n";
import {
  ConnectorsApiError,
  isClusterRefusal,
  isScheduleBusy,
} from "@/api/connectors-client";
import { scheduleTime } from "@/lib/portal/connector-schedule-time";

export function saveError(
  error: unknown,
  nextCheck?: string | null
): {
  summary: string;
  details: string;
} {
  if (isClusterRefusal(error))
    return {
      summary: i18n.t("connectors.save_error.cluster_refused"),
      details: "",
    };

  const body =
    error instanceof ConnectorsApiError
      ? (error.body as { detail?: unknown } | null)
      : null;
  const detail = typeof body?.detail === "string" ? body.detail : "";
  if (isScheduleBusy(error))
    return {
      summary: i18n.t("connectors.save_error.not_changed"),
      details: detail,
    };
  if (detail.startsWith("The schedule is saved but not in use yet"))
    return {
      summary: i18n.t("connectors.save_error.request_not_applied"),
      details: "",
    };
  if (detail.startsWith("The default schedule is not known yet"))
    return {
      summary: nextCheck
        ? i18n.t("connectors.save_error.reset_error_at", {
            time: scheduleTime(nextCheck),
          })
        : i18n.t("connectors.save_error.reset_error"),
      details: detail,
    };
  if (detail.startsWith("The schedule did not change"))
    return {
      summary: i18n.t("connectors.save_error.not_changed"),
      details: "",
    };
  return {
    summary: detail || i18n.t("connectors.save_error.save_error"),
    details: "",
  };
}
