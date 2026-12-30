import { HelpCircle } from "lucide-react";
import { useTranslation } from "react-i18next";

import { SliceSelect } from "@/components/portal/slice-select";
import {
  SidebarTrigger,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";
import { PeriodSelectorBar } from "@/components/widgets/period-selector-bar";
import { usePortalPeriod } from "@/hooks/use-portal-period";
import {
  DEFAULT_TEAM_TIME_WEEKS,
  formatChangeDay,
  resolveChangeDate,
  type TeamTimeWeeks,
} from "@/lib/portal/metrics-team-time";
import { usePortalSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useCohortOptions } from "@/lib/portal/use-cohort-options";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { cn } from "@/lib/utils";

export function PortalTopBar() {
  const { zone: activeZone, item } = useNavLocation();
  const filtered = activeZone !== "manage" && activeZone !== "custom" && item !== "scoring";

  return (
    <div
      className={cn(
        "sticky top-0 z-20 flex items-center gap-2 border-b bg-background px-4 py-2 md:px-6",
        !filtered && "lg:hidden"
      )}
    >
      <SidebarTrigger className="shrink-0 lg:hidden" />
      {filtered ? <ViewFilters /> : null}
    </div>
  );
}

function ViewFilters() {
  const { t } = useTranslation();
  const { period, customRange, setPeriod, setCustomRange } = usePortalPeriod();
  const { dims } = useCohortOptions();
  const { isFlat } = useVisibilityPolicy();
  const showPlanned = usePortalShowPlanned();
  const cohortShown = showPlanned && !isFlat;
  const { item } = useNavLocation();
  const { change, weeks } = usePortalSearch();
  const team = item === "over-time";

  return (
    // WORKAROUND: `justify-end` in a horizontal scroller pushes the overflow past the start edge, out of scroll reach.
    <div
      role="group"
      aria-label={t("common.cohort.filters")}
      className="flex min-w-0 flex-1 items-center gap-2 overflow-x-auto md:flex-wrap md:justify-end md:overflow-x-visible"
    >
      {cohortShown ? (
        <span className="flex shrink-0 items-center gap-1.5">
          <span className="hidden text-xs text-muted-foreground md:inline">
            {t("common.cohort.label")}
          </span>
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  className="cursor-help text-muted-foreground"
                  aria-label={t("common.cohort.help")}
                >
                  <HelpCircle className="size-3.5" />
                </button>
              }
            />
            <TooltipContent
              side="bottom"
              className="max-w-xs"
            >
              {t("common.cohort.tooltip")}
            </TooltipContent>
          </Tooltip>
          <SliceSelect dims={dims} />
        </span>
      ) : null}
      {team ? (
        <TeamTimeWindow
          change={change}
          weeks={weeks ?? DEFAULT_TEAM_TIME_WEEKS}
        />
      ) : (
        <PeriodSelectorBar
          period={period}
          customRange={customRange}
          onPeriodChange={setPeriod}
          onRangeChange={setCustomRange}
        />
      )}
    </div>
  );
}

function TeamTimeWindow({ change, weeks }: { change?: string; weeks: TeamTimeWeeks }) {
  const { t } = useTranslation();
  const day = resolveChangeDate(change, weeks, new Date());

  return (
    <span className="flex shrink-0 items-center gap-2 text-sm">
      <span className="rounded-md border px-3 py-1.5">
        {t("metrics_view.team_time_window", {
          date: formatChangeDay(day, true),
          days: 7 * weeks,
        })}
      </span>
      <span className="text-xs text-muted-foreground">{t("common.period.utc")}</span>
    </span>
  );
}
