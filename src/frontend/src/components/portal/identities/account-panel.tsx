import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { AccountMatch, PersonSummary } from "@/api/identity-client";
import { AccountHistory } from "@/components/portal/identities/account-history";
import { AssignSomeoneElse } from "@/components/portal/identities/assign-someone-else";
import {
  DecisionReport,
  SectionLabel,
  SeparateButton,
} from "@/components/portal/identities/panel-parts";
import { PersonSuggestion } from "@/components/portal/identities/person-suggestion";
import { useAskFirst } from "@/components/portal/identities/use-ask-first";
import { PersonLine } from "@/components/portal/person-cell";
import { Badge, Button, ItemGroup } from "@gears-frontx/ui-kit";
import { accountLabel } from "@/lib/identities/account-display";
import type { DecidedAccount, Decision } from "@/lib/identities/decision";
import { decidedAccount } from "@/lib/identities/find-rows";
import { samePerson } from "@/lib/identities/match-rows";
import { singlePress } from "@/lib/identities/single-press";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";
import type { DecideAccounts } from "@/lib/identities/use-decide";
import { useSeparateOffered } from "@/lib/identities/use-separate-offered";

function suggestions(account: AccountMatch): PersonSummary[] {
  const byEmail = account.address_holder;
  if (!byEmail || (account.person && samePerson(account.person, byEmail))) return [];
  return [byEmail];
}

function accountState(account: AccountMatch): string {
  return JSON.stringify([account.person?.person_id ?? null, account.excluded, account.bound_by_operator]);
}

export function AccountPanel({
  account,
  running,
  onDecide,
}: {
  account: AccountMatch;
  running: boolean;
  onDecide: DecideAccounts;
}) {
  const { t } = useTranslation();
  const [staged, setStaged] = useState<PersonSummary | null>(null);
  const [report, setReport] = useState<SequenceReport | null>(null);
  const [decidedFrom, setDecidedFrom] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);

  const holder = account.person ?? null;
  const decided = decidedAccount(account);
  const suggested = suggestions(account);
  const known = [...(holder ? [holder] : []), ...suggested];
  const separateOffered = useSeparateOffered(decided);
  const changed = decidedFrom !== null && decidedFrom !== accountState(account);

  useEffect(() => {
    // SAFETY: the button that decided can leave with the change, so the focus stays in the drawer instead of the page behind it.
    if (changed && document.activeElement === document.body) {
      root.current?.closest<HTMLElement>("[role=dialog]")?.focus();
    }
  }, [changed]);

  const decide = async (decision: Decision, accounts: readonly DecidedAccount[] = [decided]) => {
    const report = await onDecide(accounts, decision);
    if (report) setReport(report);
    if (report?.failure !== null) return;
    setStaged(null);
    setDecidedFrom(accountState(account));
  };
  const { ask, confirm } = useAskFirst({
    accounts: [decided],
    live: [decided],
    people: known,
    label: accountLabel(account),
    running,
    decide: (accounts, decision) => void decide(decision, accounts),
  });

  return (
    <div ref={root} className="flex flex-col gap-5">
      <DecisionReport report={report} />

      <section className="flex flex-col gap-2">
        <SectionLabel>{t("identities.account.holder")}</SectionLabel>
        {holder ? (
          <div className="flex items-center gap-2">
            <PersonLine person={holder} />
            <Badge variant="outline">
              {t(account.bound_by_operator ? "identities.account.by_admin" : "identities.account.automatic")}
            </Badge>
            {account.bound_by_operator ? null : (
              <Button
                type="button"
                size="sm"
                className="ms-auto"
                disabled={running}
                {...singlePress(() => void decide({ kind: "keep", person: holder }))}
              >
                {t("identities.table.confirm")}
              </Button>
            )}
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">
            {t(account.excluded ? "identities.account.excluded" : "identities.account.nobody")}
          </p>
        )}
      </section>

      {suggested.length > 0 ? (
        <section className="flex flex-col gap-2">
          <SectionLabel>{t("identities.review.suggested")}</SectionLabel>
          <ItemGroup className="gap-2" aria-label={t("identities.review.suggested")}>
            {suggested.map((person) => (
              <PersonSuggestion
                key={person.person_id}
                person={person}
                note={t("identities.account.has_email")}
                action={t("identities.review.assign", { count: 1 })}
                primary
                disabled={running}
                onDecide={() => ask({ kind: "assign", person })}
              />
            ))}
          </ItemGroup>
        </section>
      ) : null}

      <AssignSomeoneElse
        label={t(holder ? "identities.review.someone_else" : "identities.account.assign_to")}
        exclude={known}
        staged={staged}
        onStage={setStaged}
        disabled={running}
        onAssign={(person) => ask({ kind: "assign", person })}
      />

      {account.excluded && !separateOffered ? null : (
        <section className="flex flex-col gap-2">
          <SectionLabel>{t("identities.review.other_decisions")}</SectionLabel>
          <div className="flex flex-wrap items-center gap-2">
            {account.excluded ? null : (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={running}
                {...singlePress(() => ask({ kind: "not_a_person" }))}
              >
                {t("identities.review.not_a_person", { count: 1 })}
              </Button>
            )}
            <SeparateButton
              account={decided}
              disabled={running}
              onSeparate={() => ask({ kind: "separate" })}
            />
          </div>
        </section>
      )}

      <section className="flex flex-col gap-2">
        <SectionLabel>{t("identities.review.history")}</SectionLabel>
        <AccountHistory accountRef={account} known={known} />
      </section>

      {confirm}
    </div>
  );
}
