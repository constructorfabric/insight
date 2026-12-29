import { Link } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";

import type { PeopleListItem } from "@/api/identity-client";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import {
  Badge,
  Input,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@gears-frontx/ui-kit";
import { ScopeChip } from "@/components/portal/metrics-view/scope-chip";
import { useViewer } from "@/auth";
import { personName } from "@/lib/identities/person-display";
import { normalizePersonId } from "@/lib/metrics/entity";
import { usePortalScope } from "@/lib/portal/portal-nav";
import { linkTo } from "@/lib/portal/portal-routes";
import { useSearchText } from "@/lib/portal/use-search-text";
import { type ResolvedScope, useOrgScope } from "@/lib/portal/use-org-scope";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";

interface EmployeeRow {
  personId: string;
  displayName: string;
  jobTitle: string;
  department: string;
  division: string;
  supervisorName: string;
  status: string;
}

function rosterEmployees(
  roster: readonly PeopleListItem[],
  unnamed: string,
): EmployeeRow[] {
  return roster
    .map((person) => ({
      personId: person.person_id,
      displayName: personName(person) || unnamed,
      jobTitle: person.attributes.job_title ?? "",
      department: person.attributes.department ?? "",
      division: person.attributes.division ?? "",
      supervisorName: person.manager_name ?? "",
      status: person.attributes.status ?? "",
    }))
    .sort((a, b) => a.displayName.localeCompare(b.displayName));
}

function useShownRoster(orgScope: ResolvedScope): PeopleListItem[] {
  const { personId } = useViewer();
  const { directOnly } = usePortalScope();
  const { roster } = useVisibleRoster(true);
  const { pivot, members, canDirectOnly } = orgScope;
  const ownTeam =
    pivot !== null && normalizePersonId(pivot.person_id) === normalizePersonId(personId ?? "");
  const everyone = ownTeam && !(directOnly && canDirectOnly);

  return useMemo(() => {
    if (everyone) return roster;
    const shown = new Set(members.map((member) => normalizePersonId(member.person_id)));
    return roster.filter((person) => shown.has(normalizePersonId(person.person_id)));
  }, [everyone, members, roster]);
}

export function EmployeesView() {
  const { t } = useTranslation();
  const { isFlat } = useVisibilityPolicy();
  const orgScope = useOrgScope();
  const shownRoster = useShownRoster(orgScope);
  const [query, setQuery] = useSearchText("q");

  const unnamed = t("identities.person.unnamed");
  const employees = useMemo(
    () => rosterEmployees(shownRoster, unnamed),
    [shownRoster, unnamed],
  );
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return employees;
    return employees.filter((e) =>
      [e.displayName, e.jobTitle, e.department, e.division, e.supervisorName]
        .join(" ")
        .toLowerCase()
        .includes(q),
    );
  }, [employees, query]);

  const loading = orgScope.isLoading;
  const failed = orgScope.isError;
  if (loading) return <CenteredSpinner data-testid="page-people-employees" className="min-h-[60vh]" />;
  if (failed)
    return (
      <div data-testid="page-people-employees" className="mx-auto w-full max-w-md p-8">
        <ComingSoon
          variant="card"
          state="error"
          onRetry={orgScope.refetch}
        />
      </div>
    );

  return (
    <div data-testid="page-people-employees" className="flex flex-col gap-3 p-4 md:p-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight">
            {isFlat ? t("people.roster") : t("people.employees")}
          </h1>
          <ScopeChip label={orgScope.label} />
          <p className="text-sm text-muted-foreground">
            {filtered.length === employees.length
              ? t("people.people_live", { count: filtered.length })
              : t("people.people_filtered", {
                  shown: filtered.length,
                  total: employees.length,
                })}
          </p>
        </div>
        <div className="w-full max-w-xs">
          <Input
            icon={<Search />}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("people.search_placeholder")}
          />
        </div>
      </div>

      <div className="overflow-x-auto rounded-lg border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t("people.name")}</TableHead>
              <TableHead>{t("people.title")}</TableHead>
              {isFlat ? null : (
                <>
                  <TableHead>{t("people.department")}</TableHead>
                  <TableHead>{t("people.division")}</TableHead>
                  <TableHead>{t("people.manager")}</TableHead>
                </>
              )}
              <TableHead>{t("common.table.status")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {filtered.map((e) => (
              <TableRow key={e.personId}>
                <TableCell>
                  <Link
                    {...linkTo({ zone: "person", person: e.personId })}
                    search
                    className="font-medium hover:underline"
                  >
                    {e.displayName}
                  </Link>
                </TableCell>
                <TableCell>
                  {e.jobTitle || "—"}
                </TableCell>
                {isFlat ? null : (
                  <>
                    <TableCell>
                      {e.department || "—"}
                    </TableCell>
                    <TableCell>
                      {e.division || "—"}
                    </TableCell>
                    <TableCell>
                      {e.supervisorName || "—"}
                    </TableCell>
                  </>
                )}
                <TableCell>
                  {e.status ? (
                    <Badge
                      variant={
                        e.status.toLowerCase() === "active"
                          ? "success"
                          : "secondary"
                      }
                    >
                      {e.status}
                    </Badge>
                  ) : (
                    "—"
                  )}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
    </div>
  );
}
