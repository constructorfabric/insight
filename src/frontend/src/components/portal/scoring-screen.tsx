import { useCallback, useEffect } from "react";
import { useNavigate, useRouterState } from "@tanstack/react-router";

import { CustomApiError } from "@/api/custom-client";
import { useViewer } from "@/auth";
import { ScoreDetailView, ScoreListView, Status } from "@/components/portal/scoring-view";
import { pageKey, rememberChoice } from "@/lib/portal/portal-choices";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { roleChoices } from "@/lib/portal/score-role-choices";
import { useScoreDetail, useScoreList } from "@/queries/scoring";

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
  const listSort = useRouterState({ select: (state) => state.location.state.listSort });
  const chooseRole = useCallback(
    (role: string | undefined) => {
      rememberChoice(personId, "role", role, pageKey("/people/work-profiles"));
      void setSearch({ role }, { replace: true });
    },
    [setSearch, personId],
  );

  const openProfile = useCallback(
    (id: string) => {
      void navigate({
        ...linkTo({ zone: "people", person: id, item: "scoring" }),
        search: (prev) => ({ ...prev, role: search.role, sort: undefined }),
        state: { listSort: search.sort },
      });
    },
    [navigate, search.role, search.sort],
  );

  const openList = useCallback(() => {
    void navigate({
      ...linkTo({ zone: "people", item: "scoring" }),
      search: (prev) => ({ ...prev, role: search.role, sort: listSort }),
    });
  }, [navigate, search.role, listSort]);

  useEffect(() => {
    if (filterEmpty || missingRole) void setSearch({ role: undefined }, { replace: true });
  }, [filterEmpty, missingRole, setSearch]);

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
        onOpenRole={chooseRole}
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
      onRole={chooseRole}
    />
  );
}
