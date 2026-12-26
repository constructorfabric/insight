import { createFileRoute, Link, useRouterState } from "@tanstack/react-router";
import { useQuery } from "@tanstack/react-query";

import { CustomTable } from "@/components/custom/custom-table";
import { useTableSort } from "@/lib/custom/use-table-sort";
import { MetricSummary } from "@/components/custom/definition-summary";
import { EditLink } from "@/components/custom/editor/edit-link";
import { HeldBy } from "@/components/custom/held-by";
import { refusal } from "@/components/custom/refusal";
import {
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
} from "@gears-frontx/ui-kit";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { metricQuery, metricResultQuery } from "@/queries/custom";
import type { MetricResult } from "@/api/custom-client";
import { useViewer } from "@/auth";
import { RANGE_PRESETS } from "@/lib/custom/time-range";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { TEXT_BODY, TEXT_HEADING, TEXT_LABEL } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

export const Route = createFileRoute("/_shell/dashboards/metrics/$name")({
  component: MetricPage,
});

const WINDOWS = RANGE_PRESETS.filter(({ token }) => token !== "inf");

function metricIdFromPath(pathname: string): string {
  const match = pathname.match(/^\/dashboards\/metrics\/([^/]+)/);

  return match ? decodeURIComponent(match[1]) : "";
}

function MetricPage() {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const id = metricIdFromPath(pathname);
  const metric = useQuery(metricQuery(id));

  if (metric.isPending) return <CenteredSpinner data-testid="page-custom-metric" className="min-h-40" />;

  if (metric.isError) {
    return (
      <div data-testid="page-custom-metric" className="flex flex-col gap-2">
        <h1 className={cn(TEXT_HEADING, "font-mono")}>{id}</h1>
        <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
          {refusal(metric.error, "That metric is not there.")}
        </p>
        <Link
          to="/dashboards/metrics"
          search
          className={cn(
            TEXT_BODY,
            "underline decoration-dotted underline-offset-4"
          )}
        >
          Back to the catalogue
        </Link>
      </div>
    );
  }

  return (
    <div data-testid="page-custom-metric" className="flex flex-col gap-4">
      <header className="flex flex-wrap items-baseline gap-3">
        <div className="flex min-w-0 flex-col gap-1">
          <h1 className={TEXT_HEADING}>{metric.data.name}</h1>
          <Link
            to="/dashboards/metrics"
            search
            className={cn(
              TEXT_BODY,
              "self-start underline decoration-dotted underline-offset-4"
            )}
          >
            Back to the catalogue
          </Link>
        </div>
        <span className="ms-auto">
          <EditLink kind="metrics" id={id} name={metric.data.name} />
        </span>
      </header>

      <Card>
        <CardHeader>
          <CardTitle>Query</CardTitle>
        </CardHeader>
        <CardContent>
          <MetricSummary definition={metric.data.definition} />
          <p className={cn(TEXT_LABEL, "mt-3 text-muted-foreground")}>
            {metric.data.clock
              ? `Windowed by ${metric.data.clock.field}, the ${metric.data.clock.from === "dataset" ? "dataset's main date" : "metric's own date"}.`
              : "Nothing dates this metric: every run reads all time."}
          </p>
        </CardContent>
      </Card>

      <Run id={id} windowed={metric.data.clock !== undefined} />

      <HeldBy kind="metrics" id={id} />
    </div>
  );
}

function Run({ id, windowed }: { id: string; windowed: boolean }) {
  const { personId } = useViewer();
  const path = usePagePath();
  const range = usePortalSearch().range;
  const setSearch = useSetPortalSearch();
  const setRange = (next: string | undefined) => {
    setSearch({ range: next }, { replace: true });
    rememberChoice(personId, "range", next, pageKey(path));
  };
  const result = useQuery(
    metricResultQuery(id, range ? { range } : undefined)
  );

  return (
    <Card>
      <CardHeader className="flex flex-row flex-wrap items-center gap-2">
        <CardTitle>Result</CardTitle>
        {windowed ? (
          <span className="ms-auto flex flex-wrap items-center gap-1">
            <Window
              label="All time"
              chosen={range === undefined}
              onPick={() => setRange(undefined)}
            />
            {WINDOWS.map(({ token, label }) => (
              <Window
                key={token}
                label={label}
                chosen={range === token}
                onPick={() => setRange(token)}
              />
            ))}
          </span>
        ) : null}
      </CardHeader>
      <CardContent>
        {result.isPending ? (
          <CenteredSpinner className="min-h-24" />
        ) : result.isError ? (
          <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
            {refusal(result.error, "The metric could not be run.")}
          </p>
        ) : result.data.rows.length === 0 ? (
          <p className={cn(TEXT_BODY, "text-muted-foreground")}>
            No rows for this window.
          </p>
        ) : (
          <>
            <p className={cn(TEXT_LABEL, "mb-2 text-muted-foreground")}>
              {result.data.rows.length}{" "}
              {result.data.rows.length === 1 ? "row" : "rows"}
            </p>
            <MetricTable result={result.data} />
          </>
        )}
      </CardContent>
    </Card>
  );
}

function MetricTable({ result }: { result: MetricResult }) {
  const sort = useTableSort(result.columns);
  return <CustomTable result={result} order={sort.order} onOrder={sort.onOrder} />;
}

function Window({
  label,
  chosen,
  onPick,
}: {
  label: string;
  chosen: boolean;
  onPick: () => void;
}) {
  return (
    <Button
      variant={chosen ? "secondary" : "ghost"}
      size="sm"
      aria-pressed={chosen}
      onClick={onPick}
    >
      {label}
    </Button>
  );
}
