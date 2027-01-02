import type {
  AccountBinding,
  AccountMatch,
  AttentionItem,
  CorrectionItemResult,
  CorrectionResponse,
  PersonAccountEntry,
  PersonSummary,
  ResolutionRates,
  WireAccountRef,
} from "@/api/identity-client";

import { ADMIN, AUTOMATION, initialAccounts, type MockAccount, rosterPeople } from "./identity-seed";

interface MockState {
  accounts: MockAccount[];
  people: Map<string, PersonSummary>;
  minted: number;
}

function freshState(): MockState {
  return { accounts: initialAccounts(), people: rosterPeople(), minted: 0 };
}

let state = freshState();

export function resetIdentityMock(): void {
  state = freshState();
}

const keyOf = (ref: { source: string; source_id: string; account_id: string }) =>
  `${ref.source}|${ref.source_id}|${ref.account_id}`;

function find(ref: WireAccountRef): MockAccount | undefined {
  const key = keyOf({ source: ref.source, source_id: ref.source_id, account_id: ref.id });
  return state.accounts.find((each) => keyOf(each) === key);
}

function card(personId: string | null): PersonSummary | null {
  return personId ? (state.people.get(personId) ?? { person_id: personId }) : null;
}

function emailHolder(email: string | null): PersonSummary | null {
  if (!email) return null;
  const needle = email.toLowerCase();
  return [...state.people.values()].find((person) => person.email?.toLowerCase() === needle) ?? null;
}

export function mockPeople(): PersonSummary[] {
  return [...state.people.values()];
}

export function attention(sources: readonly string[], kinds: readonly string[]): AttentionItem[] {
  return state.accounts
    .filter((each) => each.review !== null)
    .filter((each) => sources.length === 0 || sources.includes(each.source))
    .filter((each) => kinds.length === 0 || kinds.includes(each.review ?? ""))
    .map((each) => ({
      kind: each.review ?? "",
      source: each.source,
      source_id: each.source_id,
      account_id: each.account_id,
      email: each.email,
      username: each.username,
      display_name: each.display_name ?? null,
      job_title: each.job_title ?? null,
      department: each.department ?? null,
      status: each.status ?? null,
      manager_email: each.manager_email ?? null,
      bound_to: each.person_id,
      candidates: each.candidates.flatMap((id) => card(id) ?? []),
    }));
}

export function rates(): ResolutionRates {
  const queued = attention([], []);
  return {
    observed: state.accounts.length,
    bound: state.accounts.filter((each) => each.person_id).length,
    pending: queued.length,
    no_source_id: queued.filter((each) => each.kind === "no_source_id").length,
    no_evidence: queued.filter((each) => each.kind === "no_evidence").length,
    excluded: state.accounts.filter((each) => each.excluded).length,
  };
}

export function accountMatches(): AccountMatch[] {
  return state.accounts.map((each) => ({
    source: each.source,
    source_id: each.source_id,
    account_id: each.account_id,
    email: each.email,
    username: each.username,
    display_name: each.display_name ?? null,
    person: card(each.person_id),
    excluded: each.excluded,
    bound_by_operator: each.history[0]?.by_operator ?? false,
    address_holder: each.person_id ? null : emailHolder(each.email),
  }));
}

export function accountBinding(ref: WireAccountRef): AccountBinding {
  const found = find(ref);
  return {
    source: ref.source,
    source_id: ref.source_id,
    account_id: ref.id,
    person_id: found?.person_id ?? null,
    history: found?.history ?? [],
    operations: [],
  };
}

export function personAccounts(personId: string): PersonAccountEntry[] {
  return state.accounts
    .filter((each) => each.person_id === personId)
    .map((each) => ({
      source: each.source,
      source_id: each.source_id,
      account_id: each.account_id,
      email: each.email,
      username: each.username,
      bound_by_operator: each.history[0]?.by_operator ?? false,
    }));
}

function record(target: MockAccount, personId: string, reason: string): void {
  target.history = [
    {
      person_id: personId,
      person: card(personId),
      author_person_id: ADMIN,
      author: card(ADMIN),
      by_operator: true,
      reason,
      recorded_at: new Date().toISOString(),
    },
    ...target.history,
  ];
}

function answer(results: CorrectionItemResult[], extra: Partial<CorrectionResponse> = {}): CorrectionResponse {
  return {
    applied: results.filter((each) => each.outcome === "applied").length,
    already_decided: results.filter((each) => each.outcome === "already_decided").length,
    items: results,
    ...extra,
  };
}

const result = (ref: WireAccountRef, outcome: string): CorrectionItemResult => ({
  source: ref.source,
  source_id: ref.source_id,
  account_id: ref.id,
  outcome,
});

export function bind(bindings: ReadonlyArray<{ account: WireAccountRef; person_id: string }>): CorrectionResponse {
  return answer(
    bindings.map(({ account: ref, person_id }) => {
      const target = find(ref);
      if (!target) return result(ref, "not_found");
      if (target.person_id === person_id && target.review === null) {
        return result(ref, "already_decided");
      }
      target.person_id = person_id;
      target.excluded = false;
      target.review = null;
      record(target, person_id, "operator-bind");
      return result(ref, "applied");
    }),
  );
}

export function exclude(ref: WireAccountRef): CorrectionResponse {
  const target = find(ref);
  if (!target) return answer([result(ref, "not_found")]);
  if (target.excluded) return answer([result(ref, "already_decided")]);
  record(target, target.person_id ?? AUTOMATION, "operator-exclude");
  target.person_id = null;
  target.excluded = true;
  target.review = null;
  return answer([result(ref, "applied")]);
}

export function detach(ref: WireAccountRef): CorrectionResponse {
  const target = find(ref);
  if (!target) return answer([result(ref, "not_found")]);
  state.minted += 1;
  const personId = `01900000-0000-7000-8000-${String(state.minted).padStart(12, "0")}`;
  state.people.set(personId, {
    person_id: personId,
    display_name: target.display_name ?? null,
    email: target.email,
    provisional: true,
  });
  target.person_id = personId;
  target.excluded = false;
  target.review = null;
  record(target, personId, "operator-detach");
  return answer([result(ref, "applied")], { new_person_id: personId });
}

export function merge(sourcePersonId: string, targetPersonId: string): CorrectionResponse {
  const moved = state.accounts.filter((each) => each.person_id === sourcePersonId);
  for (const each of moved) {
    each.person_id = targetPersonId;
    record(each, targetPersonId, "operator-merge");
  }
  for (const each of state.accounts) {
    each.candidates = [
      ...new Set(each.candidates.map((id) => (id === sourcePersonId ? targetPersonId : id))),
    ];
  }
  state.people.delete(sourcePersonId);
  return answer(
    moved.map((each) => ({
      source: each.source,
      source_id: each.source_id,
      account_id: each.account_id,
      outcome: "applied",
    })),
  );
}
