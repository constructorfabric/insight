import { createFileRoute, Link, useRouterState } from "@tanstack/react-router";
import { useQuery } from "@tanstack/react-query";

import type { MetricResult, RunOptions, Widget } from "@/api/custom-client";
import { CustomWidget } from "@/components/custom/custom-widget";
import { WidgetSummary } from "@/components/custom/definition-summary";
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
import { previousOptions } from "@/lib/custom/board-range";
import { drawsBucket } from "@/lib/custom/draws-bucket";
import { metricQuery, metricResultQuery, widgetQuery } from "@/queries/custom";
import { useViewer } from "@/auth";
import { RANGE_PRESETS } from "@/lib/custom/time-range";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { useTableSort } from "@/lib/custom/use-table-sort";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { TEXT_BODY, TEXT_HEADING, TEXT_LABEL } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

export const Route = createFileRoute("/_shell/dashboards/widgets/$name")({
  component: WidgetPage,
});

const WINDOWS = RANGE_PRESETS.filter(({ token }) => token !== "inf");

function widgetIdFromPath(pathname: string): string {
  const match = pathname.match(/^\/dashboards\/widgets\/([^/]+)/);

  return match ? decodeURIComponent(match[1]) : "";
}

function WidgetPage() {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const id = widgetIdFromPath(pathname);
  const widget = useQuery(widgetQuery(id));

  if (widget.isPending)
    return (
      <CenteredSpinner data-testid="page-custom-widget" className="min-h-40" />
    );

  if (widget.isError) {
    return (
      <div data-testid="page-custom-widget" className="flex flex-col gap-2">
        <h1 className={cn(TEXT_HEADING, "font-mono")}>{id}</h1>
        <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
          {refusal(widget.error, "That widget is not there.")}
        </p>
        <Link
          to="/dashboards/widgets"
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
    <div data-testid="page-custom-widget" className="flex flex-col gap-4">
      <header className="flex flex-wrap items-baseline gap-3">
        <div className="flex min-w-0 flex-col gap-1">
          <h1 className={TEXT_HEADING}>{widget.data.name}</h1>
          <Link
            to="/dashboards/widgets"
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
          <EditLink kind="widgets" id={id} name={widget.data.name} />
        </span>
      </header>

      <Card>
        <CardHeader>
          <CardTitle>Definition</CardTitle>
        </CardHeader>
        <CardContent>
          <WidgetSummary widget={widget.data.widget} />
        </CardContent>
      </Card>

      <Drawn name={widget.data.name} widget={widget.data.widget} />

      <HeldBy kind="widgets" id={id} />
    </div>
  );
}

function Drawn({ name, widget }: { name: string; widget: Widget }) {
  const { personId } = useViewer();
  const path = usePagePath();
  const range = usePortalSearch().range;
  const setSearch = useSetPortalSearch();
  const setRange = (next: string | undefined) => {
    setSearch({ range: next }, { replace: true });
    rememberChoice(personId, "range", next, pageKey(path));
  };
  const metric = useQuery(metricQuery(widget.metric));
  const clocked = metric.data?.clock !== undefined;
  const options: RunOptions | undefined =
    range && clocked ? { range, bucket: drawsBucket(widget) } : undefined;
  const result = useQuery({
    ...metricResultQuery(widget.metric, options),
    enabled: metric.isSuccess,
  });
  const previous = previousOptions(widget, options);
  const previousResult = useQuery({
    ...metricResultQuery(widget.metric, previous),
    enabled: previous !== undefined,
  });

  return (
    <Card>
      <CardHeader className="flex flex-row flex-wrap items-center gap-2">
        <CardTitle>{widget.title ?? name}</CardTitle>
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
      </CardHeader>
      <CardContent>
        {range && metric.isSuccess && !clocked ? (
          <p className={cn(TEXT_LABEL, "mb-2 text-muted-foreground")}>
            Nothing dates this widget's metric, so every window shows all time.
          </p>
        ) : null}
        <WidgetResult
          widget={widget}
          result={result.data}
          previous={previousResult.data}
          error={result.error ?? metric.error}
          windowed={Boolean(options)}
          pending={metric.isPending || result.isPending || result.isFetching}
        />
      </CardContent>
    </Card>
  );
}

function WidgetResult({
  widget,
  result,
  previous,
  error,
  windowed,
  pending,
}: {
  widget: Widget;
  result: MetricResult | undefined;
  previous: MetricResult | undefined;
  error: unknown;
  windowed: boolean;
  pending: boolean;
}) {
  const sort = useTableSort(result?.columns ?? []);
  return (
    <CustomWidget
      widget={widget}
      result={result}
      previous={previous}
      error={error}
      windowed={windowed}
      pending={pending}
      order={sort.order}
      onOrder={sort.onOrder}
    />
  );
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
