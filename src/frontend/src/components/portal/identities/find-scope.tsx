import { useNavigate, useRouterState } from "@tanstack/react-router";
import { SearchX } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { AccountMatch, PersonSummary } from "@/api/identity-client";
import { AccountPanel } from "@/components/portal/identities/account-panel";
import { FindAccounts } from "@/components/portal/identities/find-accounts";
import { FindPeople } from "@/components/portal/identities/find-people";
import { IdentitiesEmpty } from "@/components/portal/identities/identities-empty";
import { type DrawerContent, IdentityDrawer } from "@/components/portal/identities/identity-drawer";
import { PersonPanel } from "@/components/portal/identities/person-panel";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import { accountLabel, sourceLabel } from "@/lib/identities/account-display";
import { accountKey, parseAccountKey } from "@/lib/identities/account-key";
import { personDetail, personName } from "@/lib/identities/person-display";
import { useDecide } from "@/lib/identities/use-decide";
import { type Linked, useLinkedAccount, useLinkedPerson } from "@/lib/identities/use-linked";
import { normalizePersonId } from "@/lib/metrics/entity";
import { identitiesSubject } from "@/lib/portal/thing-on-path";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch } from "@/lib/portal/portal-search";
import {
  SEARCH_DEBOUNCE_MS,
  useAccountList,
  usePersonList,
} from "@/queries/identity-resolution";

const UNRESOLVED = {
  person: {
    loading: "identities.people.loading",
    failed: "identities.people.load_failed",
  },
  account: {
    loading: "identities.account.loading",
    failed: "identities.account.load_failed",
  },
} as const;

export function FindScope({
  query,
  sources,
  searchRef,
  onClearSearch,
}: {
  query: string;
  sources: readonly string[];
  searchRef: React.RefObject<HTMLInputElement | null>;
  onClearSearch: () => void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const subject = identitiesSubject(pathname);
  const decision = useDecide();
  const filters = usePortalSearch();

  const debounced = useDebouncedValue(query, SEARCH_DEBOUNCE_MS);
  const roster = usePersonList(debounced, "browse", "roster");
  const search = useAccountList(debounced, "browse", sources);
  const people = roster.data?.pages.flatMap((page) => page.items) ?? [];
  const accountPages = search.data?.pages ?? [];
  const accounts = accountPages.flatMap((page) => page.items);

  const linkedPerson = useLinkedPerson(subject.person, people, roster.isPending);
  const linkedAccount = useLinkedAccount(
    subject.person ? undefined : subject.account,
    accounts,
    search.isPending,
  );

  const kept = { find: filters.find, src: filters.src };
  const openPerson = (person: PersonSummary) =>
    void navigate({
      ...linkTo({
        zone: "manage",
        item: "identities",
        person: normalizePersonId(person.person_id),
      }),
      search: kept,
    });
  const openAccount = (key: string) =>
    void navigate({
      ...linkTo({ zone: "manage", item: "identities", account: key }),
      search: kept,
    });
  const close = () =>
    void navigate({
      to: "/manage/identities/$mode",
      params: { mode: "find" },
      search: kept,
      replace: true,
    });

  const unresolved = (kind: keyof typeof UNRESOLVED, linked: Linked<unknown>, title: string) =>
    linked.state === "ready" || linked.state === "gone"
      ? null
      : {
          title,
          body: (
            <p aria-live="polite" className="text-sm text-muted-foreground">
              {t(UNRESOLVED[kind][linked.state])}
            </p>
          ),
        };
  const personDrawer = (linked: Linked<PersonSummary>): DrawerContent | null =>
    linked.state === "ready"
      ? {
          title: personName(linked.subject) ?? t("identities.person.unnamed"),
          description: personDetail(linked.subject) || undefined,
          body: (
            <PersonPanel
              key={normalizePersonId(linked.subject.person_id)}
              person={linked.subject}
              running={decision.running}
              onDecide={decision.decide}
              onMerged={openPerson}
            />
          ),
        }
      : unresolved("person", linked, t("identities.table.person"));
  const accountDrawer = (linked: Linked<AccountMatch>): DrawerContent | null =>
    linked.state === "ready"
      ? {
          title: accountLabel(linked.subject),
          description: sourceLabel(linked.subject),
          body: (
            <AccountPanel
              key={accountKey(linked.subject)}
              account={linked.subject}
              running={decision.running}
              onDecide={decision.decide}
            />
          ),
        }
      : unresolved(
          "account",
          linked,
          parseAccountKey(subject.account)?.account_id ?? subject.account ?? "",
        );
  const drawer = linkedPerson
    ? personDrawer(linkedPerson)
    : linkedAccount
      ? accountDrawer(linkedAccount)
      : null;

  const settled = !roster.isPending && !search.isPending;
  const failed = roster.isError || search.isError;
  const nothing = settled && !failed && people.length === 0 && accounts.length === 0;

  const gone = linkedPerson?.state === "gone" || linkedAccount?.state === "gone";
  if (gone && !debounced.trim()) return <NoAccessPage />;

  return (
    <div className="flex flex-1 flex-col gap-4">
      {gone ? <NoAccessPage /> : null}
      {nothing && debounced.trim() ? (
        <IdentitiesEmpty
          icon={<SearchX />}
          title={t("identities.find.no_matches_title")}
          description={t(sources.length > 0 ? "identities.find.no_matches" : "identities.find.no_matches_search")}
          action={{ label: t("identities.clear_search"), run: onClearSearch }}
        />
      ) : null}
      {nothing && !debounced.trim() ? (
        <p className="text-sm text-muted-foreground">{t("identities.find.none")}</p>
      ) : null}
      {nothing ? null : (
        <>
          <FindPeople
            people={people}
            list={roster}
            query={debounced}
            opened={subject.person ? normalizePersonId(subject.person) : null}
            onOpen={openPerson}
          />
          <FindAccounts
            accounts={accounts}
            list={search}
            withheld={accountPages.some((page) => page.address_holders_withheld === true)}
            selected={subject.person ? null : (subject.account ?? null)}
            running={decision.running}
            decide={decision.decide}
            searchRef={searchRef}
            onOpen={openAccount}
          />
        </>
      )}

      <IdentityDrawer content={drawer} onClose={close} />
    </div>
  );
}
