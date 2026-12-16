import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { DecisionConfirm } from "@/components/portal/identities/decision-confirm";
import { SectionLabel } from "@/components/portal/identities/panel-parts";
import { PersonFace } from "@/components/portal/person-cell";
import {
  Button,
  Checkbox,
  Item,
  ItemMedia,
  Label,
  RadioGroup,
  RadioGroupItem,
} from "@gears-frontx/ui-kit";
import { accountKey } from "@/lib/identities/account-key";
import { personName } from "@/lib/identities/person-display";
import { useCorrectionSequence } from "@/lib/identities/use-correction-sequence";
import { type AccountsToMove, useMergePersons, usePersonAccountsMany } from "@/queries/identity-resolution";

const PREVIEW_ROWS = 5;

function detailBesides(person: PersonSummary, people: readonly PersonSummary[]): string | null {
  const name = personName(person);
  const namesakes = people.filter((other) => other !== person && personName(other) === name);
  if (namesakes.length === 0) return null;
  const sharedBy = (detail: string) =>
    namesakes.some((other) => other.job_title?.trim() === detail || other.email?.trim() === detail);
  const details = [person.job_title?.trim(), person.email?.trim()].filter((detail) => detail !== undefined);
  return details.find((detail) => detail !== "" && !sharedBy(detail)) ?? null;
}

export function MergeDialog({
  people,
  onClose,
  onMerged,
}: {
  people: readonly PersonSummary[];
  onClose: () => void;
  onMerged?: (kept: PersonSummary) => void;
}) {
  const { t } = useTranslation();
  const sequence = useCorrectionSequence();
  const merge = useMergePersons();
  const [keptId, setKeptId] = useState<string | null>(null);
  const [left, setLeft] = useState<ReadonlySet<string>>(new Set());

  const kept = people.find((person) => person.person_id === keptId);
  const others = kept ? people.filter((person) => person !== kept) : [];
  const taking = others.filter((person) => !left.has(person.person_id));
  const moving = usePersonAccountsMany(taking.map((person) => person.person_id));
  const plainName = (kept && personName(kept)) ?? t("identities.person.unnamed");
  const detail = kept ? detailBesides(kept, people) : null;
  const keptName = detail ? t("identities.merge.named", { name: plainName, detail }) : plainName;

  const toggle = (personId: string) =>
    setLeft((current) => {
      const next = new Set(current);
      if (!next.delete(personId)) next.add(personId);
      return next;
    });

  const confirm = async () => {
    if (!kept) return;
    const report = await sequence.run(
      taking.map(
        (person) => () =>
          merge.mutateAsync({
            source_person_id: person.person_id,
            target_person_id: kept.person_id,
          }),
      ),
      (outcome) => t("identities.merge.done", { count: outcome.applied, name: keptName }),
    );
    if (report?.failure !== null) return;
    onMerged?.(kept);
    onClose();
  };

  return (
    <DecisionConfirm
      onClose={onClose}
      title={t("identities.merge.title")}
      description={t("identities.merge.description")}
      confirmLabel={t("identities.merge.confirm")}
      destructive
      running={sequence.running}
      confirmDisabled={!kept || taking.length === 0 || !moving.ready || moving.accounts.length === 0}
      error={sequence.failure}
      onConfirm={() => void confirm()}
    >
      <div className="flex flex-col gap-3">
        <SectionLabel>{t("identities.merge.keep")}</SectionLabel>
        <RadioGroup
          value={keptId}
          onValueChange={(value) => setKeptId(String(value))}
          aria-label={t("identities.merge.keep")}
        >
          {people.map((person) => (
            <Item key={person.person_id} size="xs" render={<Label />}>
              <ItemMedia>
                <RadioGroupItem value={person.person_id} disabled={sequence.running} />
              </ItemMedia>
              <PersonFace person={person} />
            </Item>
          ))}
        </RadioGroup>

        {others.length > 1 ? (
          <>
            <SectionLabel>{t("identities.merge.merged")}</SectionLabel>
            {others.map((person) => (
              <Item key={person.person_id} size="xs" render={<Label />}>
                <ItemMedia>
                  <Checkbox
                    checked={!left.has(person.person_id)}
                    disabled={sequence.running}
                    onCheckedChange={() => toggle(person.person_id)}
                  />
                </ItemMedia>
                <PersonFace person={person} />
              </Item>
            ))}
          </>
        ) : null}

        {kept ? (
          <MergePreview nobody={taking.length === 0} moving={moving} name={keptName} />
        ) : (
          <p className="text-sm text-muted-foreground">{t("identities.merge.choose_keep")}</p>
        )}
      </div>
    </DecisionConfirm>
  );
}

function MergePreview({
  nobody,
  moving,
  name,
}: {
  nobody: boolean;
  moving: AccountsToMove;
  name: string;
}) {
  const { t } = useTranslation();
  if (nobody) {
    return <p className="text-sm text-muted-foreground">{t("identities.merge.none_chosen")}</p>;
  }
  if (moving.failed) {
    return (
      <div className="flex items-center gap-2 text-sm text-destructive">
        <span>{t("identities.merge.preview_failed")}</span>
        <Button type="button" size="sm" variant="outline" onClick={() => moving.refetch()}>
          {t("common.actions.retry")}
        </Button>
      </div>
    );
  }
  if (!moving.ready) {
    return <p className="text-sm text-muted-foreground">{t("identities.merge.preview_loading")}</p>;
  }

  return (
    <div className="text-sm">
      <p>{t("identities.merge.preview", { count: moving.accounts.length, name })}</p>
      <ul className="mt-1.5 flex flex-col gap-1">
        {moving.accounts.slice(0, PREVIEW_ROWS).map((account) => (
          <li key={accountKey(account)} className="truncate text-xs text-muted-foreground">
            {account.source} · {account.email ?? account.username ?? account.account_id}
          </li>
        ))}
      </ul>
      {moving.accounts.length > PREVIEW_ROWS ? (
        <p className="mt-1 text-xs text-muted-foreground">
          {t("identities.merge.preview_more", { count: moving.accounts.length - PREVIEW_ROWS })}
        </p>
      ) : null}
    </div>
  );
}
