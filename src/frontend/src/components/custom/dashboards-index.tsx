import { useQuery } from "@tanstack/react-query";
import { useRouterState } from "@tanstack/react-router";
import type { ReactNode } from "react";

import type { DashboardListed } from "@/api/custom-client";
import {
  DefinitionCount,
  MoreDefinitions,
  type Paging,
} from "@/components/custom/definition-paging";
import { BrowseChips } from "@/components/custom/dashboard-browse";
import { DashboardCard } from "@/components/custom/dashboard-card";
import { DefinitionSearch } from "@/components/custom/definition-search";
import { NewLink } from "@/components/custom/editor/edit-link";
import { OrphanedDashboards } from "@/components/custom/orphaned";
import { DashboardsEmpty } from "@/components/custom/dashboards-empty";
import { PickedTags, TagFilter } from "@/components/custom/tag-filter";
import { LoadError } from "@/components/portal/load-error";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { useDefinitionCatalogue } from "@/hooks/use-definition-catalogue";
import { useTagPicks } from "@/hooks/use-tag-picks";
import type { FolderShown } from "@/lib/custom/dashboards-empty";
import { folderFromPath } from "@/lib/portal/thing-on-path";
import { useAssistantAvailable } from "@/lib/portal/use-assistant-available";
import { usePortalSearch } from "@/lib/portal/portal-search";
import { foldersQuery } from "@/queries/custom";
import { useIsAdmin } from "@/queries/identity-me";
import { TEXT_TITLE } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

const UNFILED = "unfiled";
const HEADING = "Dashboards";

function folderShown(folder: string | undefined): FolderShown | undefined {
  if (!folder) return undefined;
  return folder === UNFILED ? "unfiled" : "named";
}

type Shown =
  | { state: "ready"; heading: string; folder?: string }
  | { state: "pending"; heading: string }
  | { state: "denied" }
  | { state: "failed"; retry: () => void };

function useShownFolder(): Shown {
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const asked = folderFromPath(pathname);
  const folders = useQuery({
    ...foldersQuery(),
    enabled: asked != null && asked !== UNFILED,
  });

  if (!asked) return { state: "ready", heading: HEADING };
  if (asked === UNFILED) return { state: "ready", folder: UNFILED, heading: "Unfiled" };
  if (folders.isError) return { state: "failed", retry: () => void folders.refetch() };
  if (!folders.data) return { state: "pending", heading: HEADING };

  const found = folders.data.folders.find((folder) => folder.id === asked);
  return found
    ? { state: "ready", folder: found.id, heading: found.name }
    : { state: "denied" };
}

export function DashboardsIndex() {
  const { owned, tag } = usePortalSearch();
  const { isAdmin } = useIsAdmin();
  const assistant = useAssistantAvailable();
  const shown = useShownFolder();
  const folder = shown.state === "ready" ? shown.folder : undefined;
  const tags = useTagPicks();
  const catalogue = useDefinitionCatalogue("dashboards", {
    folder,
    tags: tags.picked,
    owned,
    enabled: shown.state === "ready" && !tags.pending,
  });
  const unnarrowed =
    shown.state === "ready" &&
    !folder &&
    !owned &&
    !tags.pending &&
    tags.picked.length === 0 &&
    !catalogue.paging.searching;

  if (shown.state === "failed") return <LoadError onRetry={shown.retry} />;
  if (shown.state === "denied") return <NoAccessPage />;

  return (
    <>
      <header
        data-testid="page-custom-dashboards"
        className="mb-4 flex flex-wrap items-start gap-3"
      >
        <h1 className={cn(TEXT_TITLE, "min-w-0 grow")}>{shown.heading}</h1>
        {isAdmin ? <NewLink kind="dashboards" noun="dashboard" /> : null}
      </header>
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <DefinitionSearch
          label="Search dashboards"
          value={catalogue.search.value}
          onChange={catalogue.search.onChange}
        />
        <TagFilter tags={tags.tags} picked={tags.picked} onPick={tags.pick} />
        <PickedTags picked={tags.picked} onPick={tags.pick} />
        <DefinitionCount
          total={catalogue.paging.total}
          noun="dashboards"
          searching={catalogue.paging.searching}
        />
      </div>
      {folder || shown.state === "pending" || tags.pending ? null : (
        <BrowseChips owned={owned} tag={tag} counted={tags.picked} />
      )}
      <CustomDashboardList
        dashboards={catalogue.items}
        isLoading={catalogue.isLoading || shown.state === "pending"}
        isError={catalogue.isError}
        onRetry={catalogue.refetch}
        paging={catalogue.paging}
        empty={
          <DashboardsEmpty
            owned={owned}
            folder={folderShown(folder)}
            searching={catalogue.paging.searching}
            tagged={tags.picked.length > 0}
            isAdmin={isAdmin}
            assistant={assistant}
            onClearSearch={() => catalogue.search.onChange("")}
            onClearFilters={() => {
              catalogue.search.onChange("");
              tags.pick([]);
            }}
          />
        }
      />
      {isAdmin && unnarrowed ? <OrphanedDashboards /> : null}
    </>
  );
}

function CustomDashboardList({
  dashboards,
  isLoading,
  isError,
  onRetry,
  paging,
  empty,
}: {
  dashboards: DashboardListed[] | undefined;
  isLoading: boolean;
  isError: boolean;
  onRetry: () => void;
  paging: Paging;
  empty: ReactNode;
}) {
  if (isLoading) return <CenteredSpinner className="min-h-40" />;
  if (isError) {
    return (
      <ComingSoon
        variant="card"
        state="error"
        label="Couldn't load the dashboard list."
        onRetry={onRetry}
      />
    );
  }

  if (!dashboards) return null;

  if (dashboards.length === 0) return empty;

  return (
    <>
      <ul className="grid grid-cols-1 gap-3 @xl:grid-cols-2 @5xl:grid-cols-3">
        {dashboards.map((dashboard) => (
          <li key={dashboard.id}>
            <DashboardCard dashboard={dashboard} />
          </li>
        ))}
      </ul>
      <MoreDefinitions {...paging} />
    </>
  );
}
