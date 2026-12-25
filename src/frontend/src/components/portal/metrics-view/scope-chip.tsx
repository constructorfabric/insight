import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";

import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { forgetStoredTeam } from "@/lib/portal/portal-choices";
import { linkTo } from "@/lib/portal/portal-routes";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useVisibilityPolicy } from "@/queries/identity-me";

export function ScopeChip({ label }: { label: string }) {
  const { t } = useTranslation();
  const { personId } = useViewer();
  const { person, item } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const navigate = useNavigate();

  const scopedToSomeoneElse =
    !isFlat &&
    person !== "" &&
    normalizePersonId(person) !== normalizePersonId(personId ?? "");
  if (!scopedToSomeoneElse) return null;

  return (
    <span className="flex items-center gap-1 rounded-full border bg-muted/50 py-0.5 ps-3 pe-1 text-sm">
      <span className="text-muted-foreground">{t("metrics_view.scoped")}</span>
      <span className="font-medium">{label}</span>
      <button
        type="button"
        aria-label={t("metrics_view.clear_scope", { label })}
        onClick={() => {
          if (!personId) return;
          forgetStoredTeam(personId);
          void navigate(
            linkTo({
              zone: "people",
              person: personId,
              item: item ?? "metrics",
            }),
          );
        }}
        className="flex size-5 cursor-pointer items-center justify-center rounded-full text-muted-foreground hover:bg-muted hover:text-foreground"
      >
        <X className="size-3.5" />
      </button>
    </span>
  );
}
