import { useMemo, type ReactNode } from "react";
import type { UseQueryResult } from "@tanstack/react-query";
import { Search } from "lucide-react";
import {
  addDays as addCalendarDays,
  differenceInCalendarDays,
  eachDayOfInterval,
  parseISO,
} from "date-fns";
import { BarChart, CartesianGrid, XAxis } from "recharts";

import { ChartBar, YAxis } from "@/components/chart-series";
import type {
  UsageActionsSort,
  UsageDay,
  UsageList,
  UsagePagesSort,
  UsagePeopleSort,
  UsageRange,
} from "@/api/usage-client";
import {
  type ChartConfig,
  ChartContainer,
  ChartTooltip,
  ChartTooltipContent,
  Input,
} from "@gears-frontx/ui-kit";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import {
  MAX_DATE_RANGE_DAYS,
  resolveDateRange,
  toISODate,
} from "@/api/period-to-date-range";
import { PeriodSelectorBar } from "@/components/widgets/period-selector-bar";
import { FeedbackTable } from "@/components/portal/platform-usage-feedback";
import {
  PersonName,
  TruncatedCell,
  VirtualTable,
} from "@/components/portal/usage-table";
import { useSearchNeedle } from "@/hooks/use-search-needle";
import { useUsageOrder } from "@/hooks/use-usage-order";
import {
  useUsageActions,
  useUsagePages,
  useUsagePeople,
  useUsageSummary,
} from "@/queries/usage";
import { formatDate, formatMetricNumber, formatUtcClock } from "@/lib/format";
import { screenLabel } from "@/lib/portal/screen-label";
import { useViewer } from "@/auth";
import { pageKey, rememberChoice, rememberVisitSearch } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { TEXT_FIGURE, TEXT_LABEL, TEXT_NAME } from "@/lib/type-scale";
import type { CustomRange, PeriodValue } from "@/types/insight";
import { chartColor } from "@/lib/chart-palette";

function daysBetween(from: string, to: string): number {
  return differenceInCalendarDays(parseISO(to), parseISO(from));
}

function addDays(day: string, days: number): string {
  return toISODate(addCalendarDays(parseISO(day), days));
}

function utcToday(): string {
  return new Date().toISOString().slice(0, 10);
}

function slideToUtcToday(
  resolved: { from: string; to: string },
  today: string
): UsageRange {
  const shift = daysBetween(resolved.to, today);
  return { since: addDays(resolved.from, shift), until: addDays(resolved.to, shift) };
}

function fillRange(days: UsageDay[], range: UsageRange): UsageDay[] {
  if (!range.since || !range.until) return days;
  const counted = new Map(days.map((d) => [d.day, d]));
  return eachDayOfInterval({
    start: parseISO(range.since),
    end: parseISO(range.until),
  })
    .slice(0, MAX_DATE_RANGE_DAYS)
    .map((date) => {
      const day = toISODate(date);
      return counted.get(day) ?? { day, visits: 0, visitors: 0 };
    });
}

export function PlatformUsage() {
  const { personId } = useViewer();
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const period = search.period ?? "month";
  const customRange = useMemo(
    () => (search.from && search.to ? { from: search.from, to: search.to } : null),
    [search.from, search.to],
  );
  const range = useMemo(() => {
    const resolved = resolveDateRange(period, customRange);
    if (customRange) return { since: resolved.from, until: resolved.to };
    return slideToUtcToday(resolved, utcToday());
  }, [period, customRange]);
  const plottedRange = useMemo(() => ({ from: range.since, to: range.until }), [range]);
  const choosePeriod = (next: PeriodValue) => {
    setSearch({ period: next, from: undefined, to: undefined });
    rememberChoice(personId, "period", next, pageKey("/manage/usage"));
    rememberChoice(personId, "from", undefined, pageKey("/manage/usage"));
    rememberChoice(personId, "to", undefined, pageKey("/manage/usage"));
  };
  const chooseRange = (next: CustomRange | null) => {
    setSearch({ from: next?.from, to: next?.to });
    rememberChoice(personId, "from", next?.from, pageKey("/manage/usage"));
    rememberChoice(personId, "to", next?.to, pageKey("/manage/usage"));
  };

  return (
    <div data-testid="page-manage-platform-usage" className="flex w-full flex-col gap-6 p-6">
      <PeriodSelectorBar
        period={period}
        customRange={customRange}
        activeRange={plottedRange}
        onPeriodChange={choosePeriod}
        onRangeChange={chooseRange}
      />

      <UsageSummary range={range} />
      <PeopleTable range={range} />
      <PagesTable range={range} />
      <EventsTable range={range} />
      <FeedbackTable range={range} />
    </div>
  );
}

function UsageSummary({ range }: { range: UsageRange }) {
  const summary = useUsageSummary(range);

  if (summary.isPending) return <CenteredSpinner />;
  if (summary.isError || !summary.data) {
    return (
      <div className="mx-auto w-full max-w-md p-8">
        <ComingSoon variant="card" state="empty" label="Usage could not be loaded" />
      </div>
    );
  }

  const { totals } = summary.data;
  const by_day = fillRange(summary.data.by_day, {
    since: summary.data.since || range.since,
    until: summary.data.until || range.until,
  });

  return (
    <>
      <div className="grid gap-4 sm:grid-cols-3">
        <Kpi label="visits" value={totals.visits} />
        <Kpi label="people" value={totals.visitors} />
        <Kpi label="pages opened" value={totals.page_views} />
      </div>

      <section className="flex flex-col gap-2">
        <h3 className={TEXT_NAME}>Visits per day</h3>
        {by_day.length === 0 ? <Empty /> : <VisitsChart days={by_day} />}
      </section>
    </>
  );
}

const CHART_CONFIG = {
  visits: { label: "Visits", color: chartColor(0) },
} satisfies ChartConfig;

function dayTick(day: string): string {
  return formatDate(day, "d MMM");
}

function VisitsChart({ days }: { days: UsageDay[] }) {
  return (
    <ChartContainer config={CHART_CONFIG} className="w-full" style={{ height: 160 }}>
      <BarChart data={days} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
        <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
        <XAxis
          dataKey="day"
          tickFormatter={dayTick}
          tick={{ fontSize: 10, fill: "var(--muted-foreground)" }}
          tickLine={false}
          axisLine={false}
          interval="preserveStartEnd"
          minTickGap={16}
        />
        <YAxis
          allowDecimals={false}
          width={28}
          tick={{ fontSize: 10, fill: "var(--muted-foreground)" }}
          tickLine={false}
          axisLine={false}
        />
        <ChartTooltip content={<ChartTooltipContent />} />
        <ChartBar dataKey="visits" fill="var(--color-visits)" />
      </BarChart>
    </ChartContainer>
  );
}

function Kpi({ label, value }: { label: string; value: number }) {
  return (
    <div className="rounded-lg border p-4">
      <div className={TEXT_FIGURE}>{formatMetricNumber(value, "integer")}</div>
      <div className={TEXT_LABEL}>{label}</div>
    </div>
  );
}

function Empty({ label = "No usage in this period yet" }: { label?: string }) {
  return <ComingSoon variant="row" state="empty" label={label} />;
}

function ListSection<T>({
  title,
  failure,
  query,
  aside,
  emptyLabel,
  children,
}: {
  title: string;
  failure: string;
  query: UseQueryResult<UsageList<T>>;
  aside?: ReactNode;
  emptyLabel?: string;
  children: (rows: T[], pending: boolean) => ReactNode;
}) {
  return (
    <section className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h3 className={TEXT_NAME}>{title}</h3>
        {aside}
      </div>
      {query.isPending ? (
        <CenteredSpinner />
      ) : query.isError || !query.data ? (
        <ComingSoon variant="row" state="empty" label={failure} />
      ) : query.data.items.length === 0 ? (
        <Empty label={emptyLabel} />
      ) : (
        children(query.data.items, query.isPlaceholderData)
      )}
    </section>
  );
}

function VisitorSearch({
  value,
  onChange,
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <div className="w-full sm:w-56">
      <Input
        type="search"
        icon={<Search />}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        placeholder="Search visitors"
        aria-label="Search visitors"
      />
    </div>
  );
}

function PeopleTable({ range }: { range: UsageRange }) {
  const order = useUsageOrder<UsagePeopleSort>("visits", "sort");
  const { personId } = useViewer();
  const typed = usePortalSearch().q ?? "";
  const setSearch = useSetPortalSearch();
  const setTyped = (value: string) => {
    setSearch({ q: value || undefined }, { replace: true });
    rememberVisitSearch(personId, "/manage/usage", value);
  };
  const search = useSearchNeedle(typed);
  const people = useUsagePeople(range, order.chosen, search);

  return (
    <ListSection
      title="Who opened it"
      failure="Visitors could not be loaded"
      query={people}
      aside={<VisitorSearch value={typed} onChange={setTyped} />}
      emptyLabel={search ? `Nobody matches “${search}”` : undefined}
    >
      {(rows, pending) => (
        <VirtualTable
          label="Who opened it"
          rows={rows}
          rowKey={(row) => row.person_id}
          order={order.shown}
          onSort={order.toggle}
          pending={pending}
          columns={[
            {
              header: "Person",
              cell: (row) => <PersonName row={row} />,
            },
            { header: "Visits", width: 6, align: "right", sortKey: "visits", cell: (row) => row.visits },
            { header: "Pages", width: 6, align: "right", sortKey: "page_views", cell: (row) => row.page_views },
            {
              header: "Last seen (UTC)",
              width: 11,
              sortKey: "last_seen",
              cell: (row) => formatUtcClock(row.last_seen, "d MMM HH:mm"),
            },
          ]}
        />
      )}
    </ListSection>
  );
}

function EventsTable({ range }: { range: UsageRange }) {
  const order = useUsageOrder<UsageActionsSort>("opens", "actions");
  const actions = useUsageActions(range, order.chosen);

  return (
    <ListSection
      title="Drill-downs and other actions"
      failure="Actions could not be loaded"
      query={actions}
    >
      {(rows, pending) => (
        <VirtualTable
          label="Drill-downs and other actions"
          rows={rows}
          rowKey={(row) => `${row.event_name}:${row.target}`}
          order={order.shown}
          onSort={order.toggle}
          pending={pending}
          columns={[
            { header: "Action", cell: (row) => row.event_name },
            {
              header: "Target",
              cell: (row) => (
                <span className="font-mono text-xs text-muted-foreground">
                  {row.target || "—"}
                </span>
              ),
            },
            { header: "Opens", width: 6, align: "right", sortKey: "opens", cell: (row) => row.opens },
            { header: "People", width: 6, align: "right", sortKey: "people", cell: (row) => row.people },
          ]}
        />
      )}
    </ListSection>
  );
}

function PagesTable({ range }: { range: UsageRange }) {
  const order = useUsageOrder<UsagePagesSort>("views", "pages");
  const pages = useUsagePages(range, order.chosen);

  return (
    <ListSection title="What they opened" failure="Pages could not be loaded" query={pages}>
      {(rows, pending) => (
        <VirtualTable
          label="What they opened"
          rows={rows}
          rowKey={(row) => row.path}
          order={order.shown}
          onSort={order.toggle}
          pending={pending}
          columns={[
            {
              header: "Page",
              cell: (row) => (
                <TruncatedCell detail={row.path}>
                  {screenLabel(row.path)}
                </TruncatedCell>
              ),
            },
            { header: "Views", width: 6, align: "right", sortKey: "views", cell: (row) => row.views },
            { header: "People", width: 6, align: "right", sortKey: "visitors", cell: (row) => row.visitors },
          ]}
        />
      )}
    </ListSection>
  );
}
