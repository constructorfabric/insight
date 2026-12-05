import { useTranslation } from "react-i18next";

import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@gears-frontx/ui-kit";
import type { SliceDim } from "@/lib/insight/slices";
import { PLANNED_SLICES } from "@/lib/insight/slices";
import { usePortalNavActions, usePortalSlice } from "@/lib/portal/portal-nav";

// WORKAROUND: Base UI Select treats "" as no selection, so "no slice" needs a non-empty value.
const WHOLE_TEAM = "whole-team";
const DIM_PREFIX = "dim:";

export function SliceSelect({ dims }: { dims: SliceDim[] }) {
  const { t } = useTranslation();
  const { setSlice } = usePortalNavActions();
  const slice = usePortalSlice();
  const teamSlice = { key: WHOLE_TEAM, label: t("common.cohort.team_all") };
  const all = [
    teamSlice,
    ...[...dims, ...PLANNED_SLICES].map((d) => ({
      key: DIM_PREFIX + d.key,
      label: d.label,
    })),
  ];
  const hasChoice = dims.length + PLANNED_SLICES.length > 0;
  const current = slice ? DIM_PREFIX + slice : WHOLE_TEAM;
  const value = all.some((d) => d.key === current) ? current : WHOLE_TEAM;
  const label = all.find((d) => d.key === value)?.label ?? t("common.cohort.team_all");
  return (
    <Select
      value={value}
      onValueChange={(v) =>
        setSlice(v?.startsWith(DIM_PREFIX) ? v.slice(DIM_PREFIX.length) : "")
      }
    >
      <SelectTrigger
        size="sm"
        aria-label={t("common.cohort.label")}
        className="w-32 md:w-44"
        disabled={!hasChoice}
        title={hasChoice ? undefined : t("common.cohort.none")}
      >
        <SelectValue>{label}</SelectValue>
      </SelectTrigger>
      <SelectContent align="end">
        <SelectGroup>
          <SelectLabel>
            {t("common.cohort.compare_against")}
          </SelectLabel>
          {all.map((d) => (
            <SelectItem key={d.key} value={d.key}>
              {d.label}
            </SelectItem>
          ))}
        </SelectGroup>
      </SelectContent>
    </Select>
  );
}
