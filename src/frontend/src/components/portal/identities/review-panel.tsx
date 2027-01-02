import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { AssignSomeoneElse } from "@/components/portal/identities/assign-someone-else";
import { MergeDialog } from "@/components/portal/identities/merge-dialog";
import { PersonSuggestion } from "@/components/portal/identities/person-suggestion";
import {
  DecisionReport,
  SectionLabel,
  SeparateButton,
} from "@/components/portal/identities/panel-parts";
import { ReviewAccounts } from "@/components/portal/identities/review-accounts";
import { useAskFirst } from "@/components/portal/identities/use-ask-first";
import { Button, ItemGroup } from "@gears-frontx/ui-kit";
import { accountKey } from "@/lib/identities/account-key";
import type { DecidedAccount, Decision } from "@/lib/identities/decision";
import { holdsEvery } from "@/lib/identities/match-rows";
import { personName } from "@/lib/identities/person-display";
import type { ReviewRow } from "@/lib/identities/review-rows";
import { singlePress } from "@/lib/identities/single-press";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";
import type { DecideAccounts } from "@/lib/identities/use-decide";

export function ReviewPanel({
  row,
  running,
  onDecide,
}: {
  row: ReviewRow;
  running: boolean;
  onDecide: DecideAccounts;
}) {
  const { t } = useTranslation();
  const [unchecked, setUnchecked] = useState<ReadonlySet<string>>(new Set());
  const [staged, setStaged] = useState<PersonSummary | null>(null);
  const [report, setReport] = useState<SequenceReport | null>(null);
  const [merging, setMerging] = useState(false);

  const checked = row.accounts.filter((account) => !unchecked.has(accountKey(account)));
  const people = row.people.map(({ person }) => person);
  const idle = !running && checked.length > 0;

  const decide = async (decision: Decision, accounts: readonly DecidedAccount[] = checked) => {
    const report = await onDecide(accounts, decision);
    if (report) setReport(report);
    if (report?.failure === null) setStaged(null);
  };
  const { ask, confirm } = useAskFirst({
    accounts: checked,
    live: row.accounts,
    people,
    label: row.label,
    running,
    decide: (accounts, decision) => void decide(decision, accounts),
  });
  const toggle = (key: string) =>
    setUnchecked((current) => {
      const next = new Set(current);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  const actionFor = (person: PersonSummary) => {
    if (!holdsEvery(person, checked)) {
      return t("identities.review.assign", { count: checked.length });
    }
    const name = personName(person) ?? t("identities.person.unnamed");
    return t("identities.review.confirm_person", { name });
  };

  return (
    <div className="flex flex-col gap-5">
      {row.reason === "other" ? null : (
        <p className="text-sm text-muted-foreground">
          {t(`identities.reasons.${row.reason}.sentence`)}
        </p>
      )}

      <DecisionReport report={report} />
      {checked.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("identities.review.none_checked")}</p>
      ) : null}

      {people.length > 0 ? (
        <section className="flex flex-col gap-2">
          <SectionLabel>{t("identities.review.suggested")}</SectionLabel>
          <ItemGroup className="gap-2" aria-label={t("identities.review.suggested")}>
            {people.map((person) => (
              <PersonSuggestion
                key={person.person_id}
                person={person}
                action={actionFor(person)}
                primary={people.length === 1}
                disabled={!idle}
                onDecide={() =>
                  holdsEvery(person, checked) ? void decide({ kind: "keep", person }) : ask({ kind: "assign", person })
                }
              />
            ))}
          </ItemGroup>
          {people.length >= 2 ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="self-start"
              disabled={running}
              onClick={() => setMerging(true)}
            >
              {t("identities.review.merge")}
            </Button>
          ) : null}
        </section>
      ) : null}

      <AssignSomeoneElse
        label={t(people.length > 0 ? "identities.review.someone_else" : "identities.account.assign_to")}
        exclude={people}
        staged={staged}
        onStage={setStaged}
        disabled={!idle}
        onAssign={(person) => ask({ kind: "assign", person })}
      />

      <section className="flex flex-col gap-2">
        <SectionLabel>{t("identities.review.other_decisions")}</SectionLabel>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!idle}
            {...singlePress(() => ask({ kind: "not_a_person" }))}
          >
            {t("identities.review.not_a_person", { count: checked.length })}
          </Button>
          <SeparateButton
            account={checked.length === 1 ? checked[0] : undefined}
            disabled={!idle}
            onSeparate={() => ask({ kind: "separate" })}
          />
        </div>
      </section>

      <ReviewAccounts
        accounts={row.accounts}
        byEmail={row.key.startsWith("email:")}
        people={people}
        unchecked={unchecked}
        onToggle={toggle}
      />

      {merging ? (
        <MergeDialog people={people} onClose={() => setMerging(false)} />
      ) : null}

      {confirm}
    </div>
  );
}
