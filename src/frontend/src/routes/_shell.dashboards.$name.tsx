import { createFileRoute, redirect, useRouterState } from "@tanstack/react-router";
import { lazy, Suspense, useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";

import {
  CustomApiError,
  type DashboardRead,
  type RunOptions,
} from "@/api/custom-client";
import { DashboardByline } from "@/components/custom/dashboard-byline";
import { DashboardPageActions } from "@/components/custom/dashboard-page-actions";
import { RangePicker } from "@/components/custom/range-picker";
import { cellRuns, runOptions, selectedRange } from "@/lib/custom/board-range";
import { dashboardIdFromPath, reservedDashboardName } from "@/lib/custom/dashboard-path";
import {
  useSetPortalSearch,
  usePortalSearch,
  validateDashboardSearch,
  type PortalSearchPatch,
} from "@/lib/portal/portal-search";
import { dashboardItems } from "@/lib/custom/dashboard-items";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import {
  dashboardReadQuery,
  dashboardWidgetResultQuery,
  dashboardWidgetsQuery,
} from "@/queries/custom";
import { dashboardSubject } from "@/lib/portal/document-title";
import { usePageTitle } from "@/lib/portal/document-title-frame";
import { TEXT_TITLE } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

const loadFrontxBoard = () => import("@/components/custom/frontx-board");

const FrontxBoard = lazy(loadFrontxBoard);

export const Route = createFileRoute("/_shell/dashboards/$name")({
  validateSearch: validateDashboardSearch,
  beforeLoad: ({ params }) => {
    if (reservedDashboardName(params.name)) {
      throw redirect({ to: "/dashboards", search: true, replace: true });
    }
  },
  component: CustomDashboardPage,
});

function CustomDashboardPage() {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const id = dashboardIdFromPath(pathname);
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const {
    data: read,
    isLoading,
    isError,
    error,
    refetch,
  } = useQuery(dashboardReadQuery(id));
  usePageTitle(
    isLoading || isError || !read
      ? null
      : dashboardSubject(read.body.title, read.name)
  );

  const offered = read?.body.time_ranges;
  const range = selectedRange(offered, read?.body.default_range, search.range);
  useFrontxPrefetch(id, read, range);

  return (
    <CustomDashboardBody
      read={read}
      isLoading={isLoading}
      isError={isError}
      error={error}
      id={id}
      onRetry={() => void refetch()}
      range={range}
      offered={offered}
      onSelectRange={(token) => setSearch({ range: token })}
      path={pathname}
      search={search as Record<string, unknown>}
      setSearch={setSearch}
    />
  );
}

// INVARIANT: each run takes the cache key that the FrontX host asks for, so the host answers it from the cache.
function useFrontxPrefetch(
  id: string,
  read: DashboardRead | undefined,
  range: string | undefined
) {
  const queryClient = useQueryClient();
  const widgets = useQuery(dashboardWidgetsQuery(id));

  useEffect(() => {
    void loadFrontxBoard();
  }, []);

  useEffect(() => {
    if (!read || !widgets.data) return;

    for (const widget of widgets.data) {
      const prefetch = (options: RunOptions | undefined) =>
        void queryClient.prefetchQuery(
          dashboardWidgetResultQuery(id, widget.id, options)
        );
      const { drawn, previous, periods } = cellRuns(
        widget,
        runOptions(widget, range)
      );

      prefetch(drawn);
      if (previous) prefetch(previous);
      if (periods) prefetch(periods);
    }
  }, [read, widgets.data, queryClient, id, range]);
}

function CustomDashboardBody({
  read,
  isLoading,
  isError,
  error,
  id,
  onRetry,
  range,
  offered,
  onSelectRange,
  path,
  search,
  setSearch,
}: {
  read: DashboardRead | undefined;
  isLoading: boolean;
  isError: boolean;
  error: Error | null;
  id: string;
  onRetry: () => void;
  range: string | undefined;
  offered: string[] | undefined;
  onSelectRange: (token: string) => void;
  path: string;
  search: Record<string, unknown>;
  setSearch: (patch: PortalSearchPatch, opts?: { replace?: boolean }) => void;
}) {
  if (isLoading)
    return (
      <CenteredSpinner
        data-testid="page-custom-dashboard"
        className="min-h-40"
      />
    );
  if (isError) {
    if (error instanceof CustomApiError && error.status === 404) {
      return <NoAccessPage />;
    }
    return (
      <ComingSoon
        variant="card"
        state="error"
        label="Couldn't load this dashboard."
        onRetry={onRetry}
      />
    );
  }
  if (!read) return null;

  const dashboard = read.body;
  const items = dashboardItems(dashboard);

  const picksRange = offered !== undefined && offered.length > 0 && range;

  return (
    <>
      {picksRange ? (
        <div
          role="toolbar"
          aria-label="Period"
          className="sticky -top-4 z-10 -mx-4 -mt-4 mb-4 flex min-h-[53px] items-center justify-end border-b bg-background px-4 py-2 md:-top-6 md:-mx-6 md:-mt-6 md:px-6"
        >
          <RangePicker
            offered={offered}
            selected={range}
            onSelect={onSelectRange}
          />
        </div>
      ) : null}
      <header
        data-testid="page-custom-dashboard"
        className="mb-6 flex flex-col gap-1.5"
      >
        <div className="flex items-start justify-between gap-3">
          <h1 className={cn(TEXT_TITLE, "min-w-0 break-words")}>
            {dashboard.title || read.name}
          </h1>
          <DashboardPageActions
            id={id}
            name={read.name}
            title={dashboard.title}
            access={read.access}
            ownerPersonId={read.ownerPersonId}
            carries={read.carries}
          />
        </div>
        <DashboardByline
          owner={read.ownerName}
          updatedAt={read.updatedAt}
          visibility={read.visibility}
          access={read.access}
          folders={read.folders}
        />
      </header>
      {items.length === 0 ? (
        <ComingSoon
          variant="card"
          state="empty"
          label="This dashboard holds no widgets yet."
        />
      ) : (
        <Suspense fallback={<CenteredSpinner className="min-h-40" />}>
          <FrontxBoard
            id={id}
            read={read}
            range={range}
            path={path}
            search={search}
            setSearch={setSearch}
          />
        </Suspense>
      )}
    </>
  );
}
