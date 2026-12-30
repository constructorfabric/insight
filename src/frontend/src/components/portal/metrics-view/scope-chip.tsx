import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";

import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { usePickTeam } from "@/lib/portal/portal-nav";
import { searchForOtherTeam, searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { filledPath, linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch } from "@/lib/portal/portal-search";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useVisibilityPolicy } from "@/queries/identity-me";

export function ScopeChip({ label }: { label: string }) {
  const { t } = useTranslation();
  const { personId } = useViewer();
  const { person, item } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const navigate = useNavigate();
  const pickTeam = usePickTeam();
  const search = usePortalSearch();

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
          pickTeam(null);
          const target = {
            zone: "people" as const,
            person: personId,
            item: item ?? "metrics",
          };
          void navigate({
            ...linkTo(target),
            search: searchKeptOnPath(
              filledPath(target),
              searchForOtherTeam(search),
              personId,
            ),
          });
        }}
        className="flex size-5 cursor-pointer items-center justify-center rounded-full text-muted-foreground hover:bg-muted hover:text-foreground"
      >
        <X className="size-3.5" />
      </button>
    </span>
  );
}
