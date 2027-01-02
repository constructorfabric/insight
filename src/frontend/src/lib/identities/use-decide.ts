import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";

import type { CorrectionResponse, PersonSummary } from "@/api/identity-client";
import {
  correctionCalls,
  type CorrectionCall,
  type DecidedAccount,
  type Decision,
  peopleOf,
} from "@/lib/identities/decision";
import { personName } from "@/lib/identities/person-display";
import {
  type ToastAction,
  useCorrectionSequence,
  type SequenceReport,
} from "@/lib/identities/use-correction-sequence";
import { normalizePersonId } from "@/lib/metrics/entity";
import { linkTo } from "@/lib/portal/portal-routes";
import type { IdentitiesSearch } from "@/lib/portal/portal-search";
import {
  useBindAccounts,
  useDetachAccount,
  useExcludeAccount,
} from "@/queries/identity-resolution";

export type DecideAccounts = (
  accounts: readonly DecidedAccount[],
  decision: Decision,
) => Promise<SequenceReport | null>;

function onlyOne(ids: readonly (string | null | undefined)[]): string | null {
  const distinct = new Set(ids.map((id) => (id ? normalizePersonId(id) : null)));
  const [only] = distinct;
  return distinct.size === 1 && only ? only : null;
}

function personAfter(
  accounts: readonly DecidedAccount[],
  decision: Decision,
  outcome: CorrectionResponse,
): string | null {
  switch (decision.kind) {
    case "assign":
    case "assign_each":
      return onlyOne(peopleOf(decision).map((person) => person.person_id));
    case "keep":
      return onlyOne(accounts.map((account) => account.bound_to));
    case "separate":
      return outcome.new_person_id ?? null;
    case "not_a_person":
      return null;
  }
}

export function useDecide() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const sequence = useCorrectionSequence();
  const bind = useBindAccounts();
  const exclude = useExcludeAccount();
  const detach = useDetachAccount();

  const send = (call: CorrectionCall, people: readonly PersonSummary[]): Promise<CorrectionResponse> => {
    switch (call.verb) {
      case "bind":
        return bind.mutateAsync({ bindings: call.bindings, people });
      case "exclude":
        return exclude.mutateAsync({ account: call.account });
      case "detach":
        return detach.mutateAsync({ account: call.account });
    }
  };

  const doneTitle = (decision: Decision, count: number): string => {
    switch (decision.kind) {
      case "assign":
        return t("identities.decisions.assigned", {
          count,
          name: personName(decision.person) ?? t("identities.person.unnamed"),
        });
      case "assign_each":
        return t("identities.decisions.assigned_each", { count });
      case "keep":
        return t("identities.decisions.kept", {
          count,
          name: personName(decision.person) ?? t("identities.person.unnamed"),
        });
      case "not_a_person":
        return t("identities.decisions.not_a_person", { count });
      case "separate":
        return t("identities.decisions.separated", { count });
    }
  };

  const viewPerson = (personId: string, name: string | null): ToastAction => ({
    label: t("identities.decisions.view_person"),
    name: name ? t("identities.decisions.view_named", { name }) : undefined,
    onClick: () =>
      void navigate({
        ...linkTo({ zone: "manage", item: "identities", person: personId }),
        search: (prev: IdentitiesSearch) => ({ find: prev.find, src: prev.src }),
      }),
  });

  const decide: DecideAccounts = (accounts, decision) => {
    const people = peopleOf(decision);
    return sequence.run(
      correctionCalls(accounts, decision).map((call) => () => send(call, people)),
      (outcome) => doneTitle(decision, outcome.applied),
      (outcome) => {
        const personId = personAfter(accounts, decision, outcome);
        if (!personId) return null;
        const after = people.find((person) => normalizePersonId(person.person_id) === personId);
        return viewPerson(personId, after ? personName(after) : null);
      },
    );
  };

  return { decide, running: sequence.running };
}
