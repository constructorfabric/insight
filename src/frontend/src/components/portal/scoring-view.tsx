import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { ArrowRight, ChevronRight, Info } from "lucide-react";
import {
  Button,
  Empty,
  EmptyHeader,
  EmptyTitle,
  Popover,
  PopoverContent,
  PopoverDescription,
  PopoverTitle,
  PopoverTrigger,
} from "@gears-frontx/ui-kit";

import { CustomApiError } from "@/api/custom-client";
import type { MetricDefinition } from "@/api/metric-definitions-client";
import type { MetricEvidenceSelection } from "@/api/metric-drilldown-client";
import type { ScoreDetail, ScoreList, ScoreMetric, ScorePillar, ScoreRow } from "@/api/scoring-client";
import type { DateRange } from "@/api/period-to-date-range";
import { useMetricEvidenceOptional } from "@/components/metric-evidence-context";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { PersonalRecordsDialog, type PersonalRecordsTarget } from "@/components/portal/personal-records-dialog";
import { useScoreDetail, useScoreList } from "@/queries/scoring";
import { useMetricDefinition } from "@/queries/metric-definitions";
import { usePersonalMetricDefinitions } from "@/queries/metrics-view";
import { formatRange } from "@/lib/date-range-label";
import { personalKey, type PersonalMetricDefinition } from "@/lib/portal/personal-metrics";
import { pageKey, rememberChoice } from "@/lib/portal/portal-choices";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { useViewer } from "@/auth";
import { roleChoices } from "@/lib/portal/score-role-choices";
import { TEXT_BODY, TEXT_EYEBROW, TEXT_NAME } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

const BAND_RAMP = ["bg-red-600", "bg-amber-500", "bg-emerald-500", "bg-emerald-700"];

type SortKey = "name" | "score" | "rank" | "delta" | `pillar:${string}`;

export function ScoringScreen({ person }: { person?: string }) {
  const search = usePortalSearch();
  const navigate = useNavigate();
  const setSearch = useSetPortalSearch();
  const list = useScoreList(search.role);
  const roster = useScoreList(undefined);
  const detail = useScoreDetail(person, search.role);
  const listShown = !person;
  const filterMatchesNobody = Boolean(search.role) && list.data?.people.length === 0;
  const filterEmpty = listShown && filterMatchesNobody;
  const missingRole =
    Boolean(search.role) &&
    list.error instanceof CustomApiError &&
    list.error.status === 404;

  const { personId } = useViewer();
  const changeSearch = useCallback(
    (change: Partial<ScoreSearch>, replace = false) => {
      setSearch({ role: change.role }, { replace });
    },
    [setSearch],
  );

  const chooseRole = useCallback(
    (role: string | undefined) => {
      rememberChoice(personId, "role", role, pageKey("/people/work-profiles"));
      changeSearch({ role }, true);
    },
    [changeSearch, personId],
  );

  const openProfile = useCallback(
    (id: string) => {
      void navigate({
        ...linkTo({ zone: "people", person: id, item: "scoring" }),
        search: (prev) => {
          const next = { ...prev, role: search.role };
          delete next.sort;
          return next;
        },
      });
    },
    [navigate, search.role],
  );

  const openList = useCallback(() => {
    void navigate({
      ...linkTo({ zone: "people", item: "scoring" }),
      search: (prev) => ({ ...prev, role: search.role }),
    });
  }, [navigate, search.role]);

  useEffect(() => {
    if (filterEmpty) changeSearch({ role: undefined }, true);
  }, [filterEmpty, changeSearch]);

  useEffect(() => {
    if (missingRole) changeSearch({ role: undefined }, true);
  }, [missingRole, changeSearch]);

  if (list.isPending || missingRole) {
    return <Status labelKey="scoring.loading" />;
  }
  if (list.error instanceof CustomApiError && list.error.status === 404) {
    return <Status labelKey="scoring.role_not_found" />;
  }
  if (list.isError) return <Status labelKey="scoring.load_failed" />;
  if (!list.data) return <Status labelKey="scoring.empty" />;

  if (person) {
    return (
      <ScoreDetailView
        detail={detail.data}
        pending={detail.isPending}
        error={detail.error}
        hideRank={detail.data?.has_reports === false}
        onOpenRole={(role) => chooseRole(role)}
        onBack={list.data?.has_reports ? openList : undefined}
      />
    );
  }

  const visibleSet = roster.data ?? (search.role ? null : list.data);
  const shown = filterEmpty ? roster.data : list.data;

  if (!shown || (filterEmpty && shown.people.length === 0)) return <Status labelKey="scoring.loading" />;

  return (
    <ScoreListView
      list={shown}
      roleChoices={roleChoices(shown, visibleSet)}
      onOpen={openProfile}
      onRole={(role) => chooseRole(role)}
    />
  );
}

interface ScoreSearch {
  role: string | undefined;
}

export function ScoreListView({
  list,
  onOpen,
  onRole,
  roleChoices,
}: {
  list: ScoreList;
  onOpen: (id: string) => void;
  onRole?: (role: string | undefined) => void;
  roleChoices: ScoreList["roles"];
}) {
  const { t } = useTranslation();
  const { personId } = useViewer();
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const sort = sortFromSearch(search.sort);
  const rows = useMemo(() => sortRows(list.people, sort), [list.people, sort]);
  const chipRowShown = roleChoices.length >= 2 || list.role != null;

  function toggle(key: SortKey) {
    const next =
      sort.key === key
        ? { key, dir: sort.dir === 1 ? -1 : 1 }
        : { key, dir: key === "name" || key === "rank" ? 1 : -1 };
    const value = next.dir === -1 ? `-${next.key}` : next.key;
    setSearch({ sort: value }, { replace: true });
    rememberChoice(personId, "sort", value, pageKey("/people/work-profiles"));
  }

  function open(id: string) {
    onOpen(id);
  }

  return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-4 p-6">
      <header className="flex items-baseline justify-between gap-4">
        <h1 className="text-xl font-semibold">{t("nav.items.scoring")}</h1>
        <p className="text-sm text-muted-foreground">
          {list.formula_version == null
            ? periodLabel(list.from, list.to)
            : t("scoring.formula.version_period", {
                version: list.formula_version,
                period: periodLabel(list.from, list.to),
              })}
        </p>
      </header>
      {chipRowShown ? (
        <div className="flex flex-wrap gap-2" role="tablist" aria-label={t("scoring.role")}>
          <RoleChip
            label={t("scoring.all_roles")}
            selected={list.role == null}
            onClick={() => onRole?.(undefined)}
          />
          {roleChoices.map((role) => (
            <RoleChip
              key={role.id}
              label={role.name}
              selected={list.role?.id === role.id}
              onClick={() => onRole?.(role.id)}
            />
          ))}
        </div>
      ) : null}
      {list.people.length === 0 ? (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>{t("scoring.role_empty")}</EmptyTitle>
          </EmptyHeader>
        </Empty>
      ) : (
        <div className="overflow-x-auto rounded-xl border">
          <table className="w-full text-sm">
            <thead className="bg-muted/40 text-left">
              <tr>
                <SortHead label={t("scoring.person")} onClick={() => toggle("name")} />
                <th className="px-3 py-2 font-medium">{t("scoring.main_role")}</th>
                <SortHead label={t("scoring.score")} onClick={() => toggle("score")} />
                <th className="px-3 py-2 font-medium">{t("scoring.band")}</th>
                {list.show_ranks ? (
                  <SortHead label={t("scoring.rank_column")} onClick={() => toggle("rank")} />
                ) : null}
                <SortHead label={t("scoring.delta")} onClick={() => toggle("delta")} />
                  {list.pillars.map((pillar) => (
                  <SortHead
                    key={pillar.id}
                    label={pillar.name}
                    onClick={() => toggle(`pillar:${pillar.id}`)}
                  />
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.person_id} className="border-t hover:bg-muted/30">
                  <td className="px-3 py-2">
                    <button type="button" className="text-left hover:underline" onClick={() => open(row.person_id)}>
                      {row.name}
                    </button>
                  </td>
                  <td className="px-3 py-2">{row.main_role?.name ?? "—"}</td>
                  <td className="px-3 py-2 tabular-nums">
                    {row.no_data ? t("scoring.no_data") : row.scored ? row.score : "—"}
                  </td>
                  <td className="px-3 py-2">
                    {row.no_data ? "—" : row.scored ? (row.band ?? "—") : t("scoring.not_scored")}
                  </td>
                  {list.show_ranks ? (
                    <td className="px-3 py-2 tabular-nums">{row.rank ?? "—"}</td>
                  ) : null}
                  <td className={cn("px-3 py-2 tabular-nums", tone(row.delta))}>{signed(row.delta)}</td>
                  {list.pillars.map((pillar) => (
                    <td key={pillar.id} className="px-3 py-2 tabular-nums">
                      {pillarText(t, pillarCell(row, pillar.id))}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

export function ScoreDetailView({
  detail,
  pending,
  error,
  onBack,
  onOpenRole,
  hideRank = false,
}: {
  detail: ScoreDetail | undefined;
  pending: boolean;
  error: unknown;
  onBack?: () => void;
  onOpenRole?: (role: string | undefined) => void;
  hideRank?: boolean;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const [records, setRecords] = useState<PersonalRecordsTarget | null>(null);

  function toggle(id: string) {
    setOpen((current) => {
      const next = new Set(current);

      if (!next.delete(id)) next.add(id);

      return next;
    });
  }

  if (pending) return <Status labelKey="scoring.loading" />;
  if (
    error instanceof CustomApiError &&
    (error.status === 403 || error.status === 404)
  ) {
    return <NoAccessPage />;
  }
  if (error || !detail) return <Status labelKey="scoring.load_failed" />;

  const subject = detail.person;
  const noData = subject.no_data === true;
  const scoreWindow: DateRange = { from: detail.from, to: dayBefore(detail.to) };

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-4 p-6">
      {onBack ? (
        <button type="button" className="self-start text-sm text-muted-foreground" onClick={onBack}>
          ← {t("scoring.all_scores")}
        </button>
      ) : null}
      <h1 className="text-xl font-semibold">
        {t("scoring.person_title", { name: subject.name })}
        {titleRole(detail) ? (
          <>
            {" · "}
            <span className="font-normal text-muted-foreground">{titleRole(detail)}</span>
          </>
        ) : null}
      </h1>
      <section className="rounded-xl border p-5">
        <div className="flex items-start justify-between gap-4">
          <div className="flex-1">
            <p className="text-sm text-muted-foreground">{t("scoring.coaching")}</p>
            {noData ? (
              <p className="mt-3 text-5xl font-semibold">{t("scoring.no_data")}</p>
            ) : (
              <p className="mt-3 text-5xl font-semibold whitespace-nowrap tabular-nums">
                {subject.score ?? "—"}{" "}
                <span className="text-lg font-normal text-muted-foreground">{t("scoring.of_100")}</span>
              </p>
            )}
          </div>
          <div className="text-right text-sm">
            {detail.formula_version == null ? null : (
              <p className="text-muted-foreground">
                {t("scoring.formula.version", { version: detail.formula_version })}
              </p>
            )}
            <p className="text-muted-foreground">
              {t("scoring.org_relative", { period: periodLabel(detail.from, detail.to) })}
            </p>
            {noData ? null : subject.scored && subject.band ? (
              <p className="mt-2 font-medium">{subject.band}</p>
            ) : (
              <p className="mt-2">{t("scoring.not_scored")}</p>
            )}
          </div>
        </div>
        {!noData && detail.bands.length > 0 ? <BandBar score={subject.score} bands={detail.bands} /> : null}
        {detail.show_ranks && !hideRank && subject.rank != null ? (
          <p className="mt-2 text-right text-sm text-muted-foreground">
            {t("scoring.median", { scored: detail.scored, median: detail.median ?? "—" })}
          </p>
        ) : null}
      </section>

      {noData ? null : subject.scored && subject.change ? (
        <ChangeBlock detail={detail} />
      ) : subject.scored ? (
        <section className="rounded-xl border p-5">
          <h2 className="font-medium">{t("scoring.whats_changed")}</h2>
          <p className="mt-1.5 text-sm text-muted-foreground">{t("scoring.no_previous_score")}</p>
        </section>
      ) : (
        <p className="text-sm text-muted-foreground">{t("scoring.not_scored_why")}</p>
      )}

      {subject.scored || noData ? (
        <section className="rounded-xl border p-5">
          <h2 className="font-medium">{t("scoring.score_pillars")}</h2>
          <p className="mt-1.5 text-sm text-muted-foreground">
            {detail.scored === 0
              ? t("scoring.score_made_of")
              : t("scoring.score_pillars_help", { scored: detail.scored })}
          </p>
          <ul className="@container mt-3 divide-y">
            {subject.pillars.map((pillar) => (
              <li key={pillar.id}>
                <button
                  type="button"
                  aria-expanded={open.has(pillar.id)}
                  className="flex w-full cursor-pointer items-center gap-3 py-3 text-left"
                  onClick={() => toggle(pillar.id)}
                >
                  <span
                    data-testid="scoring-pillar-dot"
                    className={cn(
                      "h-2.5 w-2.5 rounded-full",
                      pillarIsNa(pillar) ? "bg-muted" : bandClass(detail.bands, pillar.band),
                    )}
                  />
                  <span className="flex-1">
                    <span className="block text-xs text-muted-foreground">{pillarSummary(t, pillar)}</span>
                    <span className="font-medium">{pillar.name}</span>
                  </span>
                  <span className="flex flex-col items-end @xl:flex-row @xl:items-center @xl:gap-3">
                    <span className="text-xs text-muted-foreground @xl:text-sm">
                      {pillar.applicable === false ? "—" : (pillar.band ?? t("scoring.not_scored"))}
                    </span>
                    <span className="w-16 text-right tabular-nums">{pillar.points} pts</span>
                  </span>
                </button>
                {open.has(pillar.id) ? (
                  <ul
                    aria-label={t("scoring.pillar_metrics", { label: pillar.name })}
                    className="mb-3 ml-[22px] flex flex-col gap-2 text-sm @xl:gap-1"
                  >
                    {pillar.metrics.map((metric) => (
                      <li
                        key={metric.metric_id}
                        data-testid="scoring-metric-row"
                        className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 @xl:flex @xl:items-center @xl:gap-x-1.5"
                      >
                        <span className="flex min-w-0 items-center gap-1.5">
                          <span>{metric.label}</span>
                          <MetricInfo metric={metric} />
                        </span>{" "}
                        <span className="hidden text-muted-foreground @xl:inline">—</span>{" "}
                        <span className="col-span-full row-start-2 flex flex-wrap items-center gap-x-1.5">
                          <MetricValue
                            metric={metric}
                            personId={subject.person_id}
                            personName={subject.name}
                            range={scoreWindow}
                            onOpenPersonal={setRecords}
                          />{" "}
                          <span className="text-muted-foreground">·</span>{" "}
                          <span className="tabular-nums text-muted-foreground">
                            {t("scoring.median_value", {
                              value: metric.median == null ? "—" : formatValue(metric.median, metric.unit),
                            })}
                          </span>
                        </span>
                        <MetricShare metric={metric} metrics={pillar.metrics} />
                      </li>
                    ))}
                  </ul>
                ) : null}
              </li>
            ))}
          </ul>
          {noData ? null : (
            <div data-testid="scoring-total" className="flex items-center gap-3 border-t pt-3 font-medium">
              <span className="h-2.5 w-2.5" />
              <span className="flex-1">{t("scoring.total")}</span>
              <span className="w-16 text-right tabular-nums">{subject.score} pts</span>
            </div>
          )}
        </section>
      ) : null}

      <RoleButtons detail={detail} onOpenRole={onOpenRole} />
      {subject.scored || noData ? <Calculation detail={detail} /> : null}
      <PersonalRecordsDialog target={records} range={scoreWindow} onClose={() => setRecords(null)} />
    </div>
  );
}

function MetricValue({
  metric,
  personId,
  personName,
  range,
  onOpenPersonal,
}: {
  metric: ScoreMetric;
  personId: string;
  personName: string;
  range: DateRange;
  onOpenPersonal: (target: PersonalRecordsTarget) => void;
}) {
  const { t } = useTranslation();
  const evidence = useMetricEvidenceOptional();
  const source = useSourceDefinition(metric);
  const absent = !givesScore(metric);
  const missing = !absent && metric.raw == null;
  const text = absent ? t("scoring.na") : missing ? "0" : formatValue(metric.raw, metric.unit);
  const className = cn("tabular-nums", missing && "rounded bg-amber-100 px-1", absent ? "" : versusMedian(metric));

  if (absent) return <NaValue className={className} />;

  const open = missing ? null : openRecords();

  function openRecords(): (() => void) | null {
    if (source?.kind === "personal") {
      return () => onOpenPersonal({ metric: source.definition, personId, personName, value: text });
    }
    if (source?.kind !== "builtin" || !source.definition.drilldown || !evidence) return null;

    const { metric_key: metricKey, label } = source.definition;
    const selection: MetricEvidenceSelection = {
      metric_key: metricKey,
      entity: { type: "person", id: personId },
      period: range,
      filters: [],
      display_dimensions: [],
    };

    return () =>
      evidence.openEvidenceTargets([{ selection, label }], {
        activeMetricKey: metricKey,
        title: [label, personName, text, formatRange(range.from, range.to)].join(" · "),
      });
  }

  if (!open) return <span className={className}>{text}</span>;

  return (
    <button
      type="button"
      aria-label={t("scoring.open_records", { label: metric.label })}
      className={cn(className, "cursor-pointer hover:text-primary hover:underline")}
      onClick={open}
    >
      {text}
    </button>
  );
}

type SourceDefinition =
  | { kind: "builtin"; definition: MetricDefinition }
  | { kind: "personal"; definition: PersonalMetricDefinition };

function useSourceDefinition(metric: ScoreMetric): SourceDefinition | null {
  const source = metric.source ?? null;
  const builtin = useMetricDefinition(source?.kind === "builtin" ? source.metric_key : null);
  const personal = usePersonalMetricDefinitions();

  if (source?.kind === "personal") {
    const definition = personal.data?.find((item) => item.metric_key === personalKey(source.metric_id));
    return definition ? { kind: "personal", definition } : null;
  }

  return builtin ? { kind: "builtin", definition: builtin } : null;
}

function titleRole(detail: ScoreDetail): string | null {
  if (detail.is_additional) return detail.role?.name ?? null;
  return detail.main_role?.name ?? null;
}

function roleButtonText(
  t: (key: string, values?: Record<string, unknown>) => string,
  role: { name: string; score?: number | null; band?: string | null; no_data?: boolean },
  main: boolean,
): string {
  if (role.no_data) return t("scoring.role_button_no_data", { name: role.name });
  const score = role.score == null ? "—" : role.score;
  const band = role.score == null || !role.band ? t("scoring.not_scored") : role.band;
  const key = main ? "scoring.role_button_main" : "scoring.role_button";
  return t(key, { name: role.name, score, band });
}

function RoleButtons({
  detail,
  onOpenRole,
}: {
  detail: ScoreDetail;
  onOpenRole?: (role: string | undefined) => void;
}) {
  const { t } = useTranslation();
  const buttons = detail.is_additional
    ? [
        ...(detail.main_role ? [{ role: detail.main_role, main: true, open: undefined as string | undefined }] : []),
        ...detail.additional_roles
          .filter((role) => role.id !== detail.role?.id)
          .map((role) => ({ role, main: false, open: role.id })),
      ]
    : detail.additional_roles.map((role) => ({ role, main: false, open: role.id }));
  if (buttons.length === 0) return null;
  return (
    <section className="flex flex-col gap-2">
      <h2 className="text-sm font-medium text-muted-foreground">
        {t(detail.is_additional ? "scoring.other_roles" : "scoring.additional_roles")}
      </h2>
      <div className="flex flex-wrap gap-2">
        {buttons.map(({ role, main, open }) => (
          <Button
            key={role.id}
            type="button"
            variant="outline"
            aria-label={
              role.no_data
                ? t("scoring.open_role_profile_no_data", { name: role.name })
                : t("scoring.open_role_profile", { name: role.name })
            }
            onClick={() => onOpenRole?.(open)}
          >
            {roleButtonText(t, role, main)}
          </Button>
        ))}
      </div>
    </section>
  );
}

function ChangeBlock({ detail }: { detail: ScoreDetail }) {
  const { t } = useTranslation();
  const change = detail.person.change;
  if (!change) return null;
  const wasById = new Map(change.pillars.map((pillar) => [pillar.id, pillar]));
  return (
    <section className="rounded-xl border p-5">
      <h2 className="font-medium">
        {t("scoring.whats_changed")}{" "}
        <span className="font-normal text-muted-foreground">
          {detail.compare_from && detail.compare_to
            ? periodLabel(detail.compare_from, detail.compare_to)
            : periodLabel(detail.from, detail.to)}
        </span>
      </h2>
      <div className="mt-3 grid gap-3 sm:grid-cols-3">
        <Stat label={t("scoring.total")} value={change.total} note={`${change.was} → ${change.now}`} />
        {change.from_peers != null ? (
          <Stat
            label={t("scoring.from_team")}
            value={change.from_peers}
            note={t("scoring.ranking_shifted")}
            info={t("scoring.from_team_info", { name: detail.person.name })}
          />
        ) : null}
        {change.from_this_person != null ? (
          <Stat
            label={t("scoring.from_this_person")}
            value={change.from_this_person}
            note={t("scoring.numbers_moved")}
            info={t("scoring.from_person_info", { name: detail.person.name })}
          />
        ) : null}
      </div>
      <table className="mt-4 w-full text-sm">
        <thead className="text-left text-muted-foreground">
          <tr>
            <th className="py-1 pr-3 font-medium">{t("scoring.pillar")}</th>
            <th className="py-1 pr-3 font-medium">{t("scoring.points_was")}</th>
            <th className="py-1 pr-3 font-medium">{t("scoring.now")}</th>
            <th className="py-1 font-medium">{t("scoring.delta")}</th>
          </tr>
        </thead>
        <tbody>
          {detail.person.pillars.map((pillar) => {
            const was = wasById.get(pillar.id);
            return (
              <tr key={pillar.id} className="border-t">
                <td className="py-2 pr-3">
                  <span className="mr-1">{pillar.name}</span>{" "}
                  <span className="text-muted-foreground">
                    {pillarIsNa(pillar) ? t("scoring.na") : pillarShareLabel(t, pillar)}
                  </span>
                </td>
                <td className="tabular-nums">{was?.was ?? "—"}</td>
                <td className="tabular-nums">{pillar.points}</td>
                <td className={cn("tabular-nums", tone(was?.delta ?? null))}>{signed(was?.delta ?? null)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>
  );
}

function Stat({
  label,
  value,
  note,
  info,
}: {
  label: string;
  value: number | null;
  note: string;
  info?: string;
}) {
  return (
    <div className="rounded-lg bg-muted/40 p-3">
      <p className="flex items-center gap-1 text-xs text-muted-foreground">
        {label}
        {info ? <InfoTip title={label} body={info} /> : null}
      </p>
      <p className={cn("text-2xl font-semibold tabular-nums", tone(value))}>{signed(value)}</p>
      <p className="text-xs text-muted-foreground">{note}</p>
    </div>
  );
}

function RoleChip({
  label,
  selected,
  onClick,
}: {
  label: string;
  selected: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role="tab"
      aria-selected={selected}
      className={cn(
        "rounded-full border px-3 py-1 text-sm",
        selected ? "bg-foreground text-background" : "bg-background",
      )}
      onClick={onClick}
    >
      {label}
    </button>
  );
}

function BandBar({
  score,
  bands,
}: {
  score: number | null;
  bands: Array<{ name: string; from: number; to: number }>;
}) {
  return (
    <div className="mt-4">
      <div className="relative h-3 overflow-hidden rounded-full bg-muted">
        <div className="absolute inset-0 bg-gradient-to-r from-red-600 via-amber-400 to-emerald-700" />
        {score != null ? (
          <span
            className="absolute top-0 h-full w-0.5 bg-white"
            style={{ left: `${Math.min(100, Math.max(0, score))}%` }}
          />
        ) : null}
      </div>
      <div data-testid="scoring-bands" className={cn("mt-1 flex", TEXT_EYEBROW)}>
        {bands.map((band, index) => {
          const next = bands[index + 1]?.from ?? 100;
          return (
            <span
              key={band.name}
              className="truncate text-center"
              title={band.name}
              style={{ width: `${next - band.from}%` }}
            >
              {band.name}
            </span>
          );
        })}
      </div>
    </div>
  );
}

function bandClass(bands: Array<{ name: string }>, name: string | null): string {
  const index = bands.findIndex((band) => band.name === name);
  if (index < 0 || bands.length <= 1) return BAND_RAMP[1] ?? "bg-muted";
  const slot = Math.round((index / (bands.length - 1)) * (BAND_RAMP.length - 1));
  return BAND_RAMP[slot] ?? "bg-muted";
}

function SortHead({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <th className="px-3 py-2 font-medium">
      <button type="button" className="hover:underline" onClick={onClick}>
        {label}
      </button>
    </th>
  );
}

function InfoTip({ title, body }: { title: string; body: string }) {
  const { t } = useTranslation();
  return (
    <Popover>
      <PopoverTrigger
        render={
          <button
            type="button"
            aria-label={t("metrics_view.about_metric", { label: title })}
            className="shrink-0 cursor-pointer rounded-full text-muted-foreground hover:text-foreground"
          />
        }
      >
        <Info className="size-3.5" aria-hidden />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 gap-2 p-3">
        <PopoverTitle className={TEXT_NAME}>{title}</PopoverTitle>
        <PopoverDescription className={TEXT_BODY}>{body}</PopoverDescription>
        <p className={cn(TEXT_BODY, "text-muted-foreground")}>{t("scoring.split_info")}</p>
      </PopoverContent>
    </Popover>
  );
}

function MetricInfo({ metric }: { metric: ScoreMetric }) {
  const { t } = useTranslation();
  const definition = useSourceDefinition(metric)?.definition;
  const description = definition?.description?.trim();
  const explanation = definition?.explanation?.trim();
  if (!description && !explanation) return null;

  return (
    <Popover>
      <PopoverTrigger
        render={
          <button
            type="button"
            aria-label={t("metrics_view.about_metric", { label: metric.label })}
            className="shrink-0 cursor-pointer rounded-full text-muted-foreground hover:text-foreground"
          />
        }
      >
        <Info className="size-3.5" aria-hidden />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-80 gap-2 p-3">
        <PopoverTitle className={TEXT_NAME}>{metric.label}</PopoverTitle>
        {description ? <PopoverDescription className={TEXT_BODY}>{description}</PopoverDescription> : null}
        {explanation ? (
          <div className={TEXT_BODY}>
            <p className="font-medium">{t("scoring.metric_how")}</p>
            <p className="text-muted-foreground">{explanation}</p>
          </div>
        ) : null}
      </PopoverContent>
    </Popover>
  );
}

const SCHEME_BOX = "rounded-md border bg-muted/40 px-3 py-1.5";

function Calculation({ detail }: { detail: ScoreDetail }) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const subject = detail.person;
  const scored = subject.scored && subject.score != null;
  const band = bandRange(detail.bands, subject.band);

  return (
    <section className="rounded-xl border p-5">
      <button
        type="button"
        aria-expanded={expanded}
        className="flex w-full cursor-pointer items-center gap-2 text-left font-medium"
        onClick={() => setExpanded((current) => !current)}
      >
        <ChevronRight
          aria-hidden
          className={cn("size-4 shrink-0 text-muted-foreground transition-transform", expanded && "rotate-90")}
        />
        {t("scoring.formula.toggle")}
      </button>
      {expanded ? (
        <div className={cn(TEXT_BODY, "mt-3 flex flex-col gap-4")}>
          <div>
            <h3 className="font-medium">{t("scoring.formula.how_title")}</h3>
            <ol data-testid="scoring-steps" className="mt-2 flex list-decimal flex-col gap-1 pl-5">
              <li>{t("scoring.formula.step_metric")}</li>
              <li>{t("scoring.formula.step_pillar")}</li>
              <li>{t("scoring.formula.step_points")}</li>
            </ol>
          </div>
          {scored ? (
            <div className="flex flex-col gap-3 tabular-nums">
              {subject.pillars.map((pillar) => (
                <PillarScheme key={pillar.id} pillar={pillar} />
              ))}
              <div data-testid="scoring-scheme-result" className="flex flex-wrap items-center gap-2">
                <span className={cn(SCHEME_BOX, "font-medium")}>
                  {t("scoring.formula.score_box", { score: subject.score })}
                </span>
                {band ? (
                  <>
                    <SchemeArrow />
                    <span className={SCHEME_BOX}>{t("scoring.formula.band_box", band)}</span>
                  </>
                ) : null}
              </div>
            </div>
          ) : null}
          <ul className="list-disc pl-4 text-muted-foreground">
            {detail.winsor_low != null && detail.winsor_high != null ? (
              <li>
                {t("scoring.formula.clip_rule", { low: detail.winsor_low, high: detail.winsor_high })}
              </li>
            ) : null}
            <li>{t("scoring.formula.count_rule")}</li>
            <li>{t("scoring.formula.na_rule")}</li>
            <li>{t("scoring.formula.rounding_rule")}</li>
          </ul>
        </div>
      ) : null}
    </section>
  );
}

function PillarScheme({ pillar }: { pillar: ScorePillar }) {
  const { t } = useTranslation();
  const shares = displayedShares(pillar.metrics);
  const scoring = pillar.metrics.filter((metric) => metric.applicable !== false);
  const weight = formatPercent(pillar.share ?? pillar.weight);

  return (
    <div data-testid="scoring-scheme-pillar" className="rounded-lg border p-3">
      <p className="font-medium">
        {pillar.applicable === false
          ? `${pillar.name} · ${t("scoring.na")}`
          : t("scoring.formula.pillar_head", { label: pillar.name, weight })}
      </p>
      <div className="mt-2 flex flex-wrap items-center gap-2 lg:flex-nowrap">
        <div className="flex min-w-0 flex-col gap-1.5">
          {pillar.metrics.map((metric) => (
            <div key={metric.metric_id} className={SCHEME_BOX}>
              {metric.applicable === false ? (
                <>
                  <p>
                    {t("scoring.formula.metric_value", {
                      label: metric.label,
                      value: t("scoring.na"),
                    })}
                  </p>
                  <p data-testid="scoring-scheme-metric-line">{t("scoring.formula.no_share")}</p>
                </>
              ) : (
                <p className="flex items-center gap-1">
                  {t("scoring.formula.metric_value", {
                    label: metric.label,
                    value: formatValue(metric.raw, metric.unit),
                  })}
                  <MetricInfo metric={metric} />
                </p>
              )}
              {schemeLines(t, metric, pillar.name, shares.get(metric.metric_id) ?? null, scoring.length > 1).map(
                (line) => (
                  <p
                    key={line}
                    data-testid="scoring-scheme-metric-line"
                    className="whitespace-nowrap text-muted-foreground first-letter:uppercase"
                  >
                    {line}
                  </p>
                ),
              )}
            </div>
          ))}
        </div>
        <div className="flex flex-wrap items-center gap-2 lg:shrink-0 lg:flex-nowrap">
          <SchemeArrow />
          <span className={SCHEME_BOX}>
            <span className="block whitespace-nowrap font-medium">
              {pillar.applicable === false
                ? `${pillar.name}: ${t("scoring.na")}`
                : t("scoring.formula.pillar_value_box", { label: pillar.name, value: pillar.level })}
            </span>
            {scoring.length > 1 ? (
              <span className="block max-w-60 text-muted-foreground">
                {t("scoring.formula.pillar_value_sum", {
                  terms: scoring
                    .map((metric) =>
                      t("scoring.formula.pillar_value_term", {
                        percentile: Math.round(metric.percentile ?? 0),
                        share: formatPercent(shares.get(metric.metric_id) ?? 0),
                      }),
                    )
                    .join(" + "),
                  value: pillar.level,
                })}
              </span>
            ) : null}
          </span>
          <SchemeArrow />
          <span className={cn(SCHEME_BOX, "whitespace-nowrap")}>
            {pillar.applicable === false
              ? t("scoring.na")
              : t("scoring.formula.points_box", {
                  value: pillar.level,
                  weight,
                  points: pillar.points,
                })}
          </span>
        </div>
      </div>
    </div>
  );
}

function SchemeArrow() {
  return <ArrowRight aria-hidden className="size-4 shrink-0 text-muted-foreground" />;
}

function pillarIsNa(pillar: { applicable?: boolean }): boolean {
  return pillar.applicable === false;
}

function pillarCell(row: ScoreRow, id: string): "na" | "missing" | number {
  const column = row.pillars.find((item) => item.id === id);
  if (!column) return "missing";
  if (pillarIsNa(column)) return "na";
  return column.points;
}

function pillarText(
  t: (key: string) => string,
  cell: "na" | "missing" | number,
): string | number {
  if (cell === "na") return t("scoring.na");
  if (cell === "missing") return "—";
  return cell;
}

function formatPercent(value: number): string {
  const rounded = Math.round(value * 10) / 10;
  if (Number.isInteger(rounded)) return String(rounded);
  return rounded.toFixed(1);
}

function givesScore(metric: ScoreMetric): boolean {
  return metric.applicable !== false;
}

function NaValue({ className }: { className?: string }) {
  const { t } = useTranslation();
  const describedBy = useId();
  return (
    <>
      <Popover>
        <PopoverTrigger
          render={
            <button
              type="button"
              aria-describedby={describedBy}
              className={cn(
                className,
                "cursor-pointer underline decoration-dotted underline-offset-2",
              )}
            />
          }
        >
          {t("scoring.na")}
        </PopoverTrigger>
        <PopoverContent align="start" className="w-72 p-3">
          <PopoverDescription className={TEXT_BODY}>{t("scoring.na_tooltip")}</PopoverDescription>
        </PopoverContent>
      </Popover>
      <span id={describedBy} className="sr-only">
        {t("scoring.na_tooltip")}
      </span>
    </>
  );
}

function pillarSummary(
  t: (key: string, values?: Record<string, unknown>) => string,
  pillar: ScorePillar,
): string {
  const na = pillarIsNa(pillar) || !pillar.metrics.some(givesScore);
  const share = na ? t("scoring.na") : pillarShareLabel(t, pillar);
  return `${share} · ${t("scoring.metric_count", { count: pillar.metrics.length })}`;
}

function displayedShares(metrics: ScoreMetric[]): Map<string, number> {
  const scoring = metrics.filter(givesScore);
  const portions = metricShares(scoring);
  const shares = new Map<string, number>();
  scoring.forEach((metric, index) => {
    shares.set(metric.metric_id, metric.share ?? portions[index] ?? 0);
  });
  return shares;
}

function schemeLines(
  t: (key: string, values?: Record<string, unknown>) => string,
  metric: ScoreMetric,
  pillar: string,
  share: number | null,
  several: boolean,
): string[] {
  if (!givesScore(metric)) return [];
  const lines = [
    metric.better === "less" ? t("scoring.formula.lower_is_better") : t("scoring.formula.higher_is_better"),
    t("scoring.formula.ahead", { percentile: Math.round(metric.percentile ?? 0) }),
  ];
  if (
    metric.raw === 0 &&
    metric.percentile === 0 &&
    metric.better === "more" &&
    metric.no_value !== "not_applicable"
  ) {
    lines.push(t("scoring.formula.no_points"));
  }
  if (several && share != null) {
    lines.push(t("scoring.formula.share", { share: formatPercent(share), pillar }));
  }
  return lines;
}

function MetricShare({ metric, metrics }: { metric: ScoreMetric; metrics: ScoreMetric[] }) {
  const { t } = useTranslation();
  if (!givesScore(metric)) {
    return (
      <span data-testid="scoring-metric-weight" className="ml-auto whitespace-nowrap text-muted-foreground">
        —
      </span>
    );
  }
  const fromApi = metric.share != null;
  const share = metric.share ?? displayedShares(metrics).get(metric.metric_id) ?? 0;
  const shown = formatPercent(share);
  const was = fromApi && shown !== formatPercent(metric.weight) ? formatPercent(metric.weight) : null;
  return (
    <span data-testid="scoring-metric-weight" className="ml-auto whitespace-nowrap text-muted-foreground">
      <span className="tabular-nums">{shown}%</span> <span className="text-xs">{t("scoring.of_pillar")}</span>
      {was == null ? null : <span className="text-xs"> {t("scoring.was_percent", { weight: was })}</span>}
    </span>
  );
}

function metricShares(metrics: ScoreMetric[]): number[] {
  const total = metrics.reduce((sum, metric) => sum + metric.weight, 0);
  const weighted = total > 0;
  return metrics.map((metric) =>
    Math.round(weighted ? (metric.weight / total) * 100 : 100 / metrics.length),
  );
}

function bandRange(
  bands: ScoreDetail["bands"],
  name: string | null,
): { label: string; min: number; max: number } | null {
  const band = bands.find((item) => item.name === name);
  if (!band) return null;
  return { label: band.name, min: band.from, max: band.to };
}

function Status({ label, labelKey }: { label?: string; labelKey?: string }) {
  const { t } = useTranslation();
  return <p className="p-8 text-sm text-muted-foreground">{labelKey ? t(labelKey) : label}</p>;
}

function sortFromSearch(raw: string | undefined): { key: SortKey; dir: 1 | -1 } {
  const fallback = { key: "rank" as SortKey, dir: 1 as const };
  if (!raw) return fallback;
  const dir = raw.startsWith("-") ? -1 : 1;
  const key = (raw.startsWith("-") ? raw.slice(1) : raw) as SortKey;
  if (key === "name" || key === "score" || key === "rank" || key === "delta" || key.startsWith("pillar:")) {
    return { key, dir };
  }
  return fallback;
}

function sortRows(rows: ScoreRow[], sort: { key: SortKey; dir: 1 | -1 }): ScoreRow[] {
  const copy = [...rows];
  copy.sort((left, right) => {
    if (sort.key === "name") return sort.dir * left.name.localeCompare(right.name);
    const a = numberOf(left, sort.key);
    const b = numberOf(right, sort.key);
    if (a == null && b == null) return left.name.localeCompare(right.name);
    if (a == null) return 1;
    if (b == null) return -1;
    if (a !== b) return sort.dir * (a - b);
    return left.name.localeCompare(right.name);
  });
  return copy;
}

function numberOf(row: ScoreRow, key: SortKey): number | null {
  if (key.startsWith("pillar:")) return pointsOf(row, key.slice("pillar:".length));
  if (key === "score") return row.score;
  if (key === "rank") return row.rank;
  if (key === "delta") return row.delta;
  return null;
}

function pillarShareLabel(
  t: (key: string, values?: Record<string, unknown>) => string,
  pillar: ScorePillar,
): string {
  const share = pillar.share ?? pillar.weight;
  const shown = formatPercent(share);
  const was =
    shown === formatPercent(pillar.weight)
      ? ""
      : ` ${t("scoring.was_percent", { weight: formatPercent(pillar.weight) })}`;
  return `${shown}%${was}`;
}

function pointsOf(row: ScoreRow, id: string): number | null {
  const pillar = row.pillars.find((item) => item.id === id);
  if (!pillar || pillarIsNa(pillar)) return null;
  return pillar.points;
}

function signed(value: number | null): string {
  if (value == null) return "—";
  if (value > 0) return `+${value}`;
  return String(value);
}

function tone(value: number | null | undefined): string {
  if (value == null || value === 0) return "";
  return value > 0 ? "text-success" : "text-destructive";
}

function formatRaw(value: number): string {
  if (Number.isInteger(value)) return String(value);
  return String(Number(value.toFixed(2)));
}

function versusMedian(metric: ScoreMetric): string {
  if (metric.median == null || metric.raw == null) return "";
  if (formatValue(metric.raw, metric.unit) === formatValue(metric.median, metric.unit)) return "";
  const higher = metric.raw > metric.median;
  return higher === (metric.better === "more") ? "text-success" : "text-destructive";
}

function formatValue(value: number | null, unit: string | null): string {
  if (value == null) return "—";
  if (unit === "%") return `${Math.round(value)}%`;
  return `${formatRaw(value)} ${unit ?? ""}`.trim();
}
function periodLabel(from: string, to: string): string {
  return formatRange(from, dayBefore(to));
}

function dayBefore(iso: string): string {
  const date = new Date(`${iso}T00:00:00Z`);
  date.setUTCDate(date.getUTCDate() - 1);
  return date.toISOString().slice(0, 10);
}
