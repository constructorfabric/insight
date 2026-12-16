import { act } from "@testing-library/react";
import { type Key, useMemo, useSyncExternalStore } from "react";
import { vi } from "vitest";

import type {
  AttentionItem,
  AttentionResponse,
  CorrectionResponse,
  PersonSummary,
  WireAccountRef,
  WireBinding,
} from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import { portalRouter } from "@/test/portal-router";

export const CAROL: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000c0",
  display_name: "Carol Chen",
  job_title: "Engineer",
};
export const DAN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000d0",
  display_name: "Dan Ito",
};
export const EVE: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000e0",
  display_name: "Eve Park",
};

export function item(over: Partial<AttentionItem>): AttentionItem {
  return {
    kind: "no_source_id",
    source: "github",
    source_id: "s1",
    account_id: "dev-1",
    email: "ann@example.com",
    username: null,
    candidates: [],
    ...over,
  };
}

export const ANN_GH = item({ account_id: "ann-gh", candidates: [CAROL] });
export const ANN_GL = item({ account_id: "ann-gl", source: "gitlab", candidates: [CAROL] });
export const BO = item({ kind: "contested", account_id: "bo", email: "bo@example.com", candidates: [CAROL, DAN] });
export const CY = item({
  kind: "provisioned_at_login",
  account_id: "cy",
  email: "cy@example.com",
  candidates: [DAN],
  bound_to: DAN.person_id,
});
export const BOT = item({ kind: "no_evidence", account_id: "bot-1", email: null });
export const EVERY_ITEM = [ANN_GH, ANN_GL, BO, CY, BOT];

export const workbench = {
  data: undefined as AttentionResponse | undefined,
  isError: false,
  waiting: null as string | null,
  read: vi.fn<(limit: number) => void>(),
  people: [CAROL, DAN, EVE],
  refetch: vi.fn(),
  bind: vi.fn(),
  exclude: vi.fn(),
  readers: new Set<() => void>(),
};

export function publish(items: AttentionItem[], over: Partial<AttentionResponse> = {}): void {
  workbench.data = {
    items,
    rates: { observed: 60, bound: 55, pending: 3, no_source_id: 2, no_evidence: 1, excluded: 4 },
    ...over,
  };
  for (const read of workbench.readers) read();
}

function decided(refs: readonly WireAccountRef[]): CorrectionResponse {
  const keys = new Set(
    refs.map((ref) => accountKey({ source: ref.source, source_id: ref.source_id, account_id: ref.id })),
  );
  const left = (workbench.data?.items ?? []).filter((each) => !keys.has(accountKey(each)));
  act(() => publish(left));
  return {
    applied: refs.length,
    already_decided: 0,
    items: refs.map((ref) => ({ ...ref, account_id: ref.id, outcome: "applied" })),
  };
}

export function resetWorkbench(): void {
  portalRouter.reset("/manage/identities");
  workbench.isError = false;
  workbench.waiting = null;
  workbench.read.mockReset();
  workbench.refetch.mockReset();
  workbench.bind.mockReset().mockImplementation(({ bindings }: { bindings: WireBinding[] }) =>
    Promise.resolve(decided(bindings.map((binding) => binding.account))),
  );
  workbench.exclude.mockReset().mockImplementation(({ account }: { account: WireAccountRef }) =>
    Promise.resolve(decided([account])),
  );
  publish(EVERY_ITEM);
}

function useAttention(limit: number, sources: readonly string[] = []) {
  workbench.read(limit);
  const data = useSyncExternalStore(
    (read) => {
      workbench.readers.add(read);
      return () => workbench.readers.delete(read);
    },
    () => workbench.data,
  );
  const picked = sources.join(",");
  const read = useMemo(
    () =>
      data && picked
        ? { ...data, items: data.items.filter((each) => picked.split(",").includes(each.source)) }
        : data,
    [data, picked],
  );
  const waiting = workbench.waiting === picked;
  return {
    data: waiting ? undefined : read,
    isLoading: waiting,
    isError: workbench.isError,
    isFetching: false,
    isPlaceholderData: false,
    refetch: workbench.refetch,
  };
}

function usePersonList(q: string) {
  const term = q.trim().toLowerCase();
  const items = term
    ? workbench.people.filter((person) => person.display_name?.toLowerCase().includes(term))
    : [];
  return {
    data: term ? { pages: [{ items }] } : undefined,
    isError: false,
    isFetching: false,
    isFetchingNextPage: false,
    isPlaceholderData: false,
    hasNextPage: false,
    fetchNextPage: vi.fn(),
  };
}

export async function identityQueriesMock(
  importOriginal: () => Promise<typeof import("@/queries/identity-resolution")>,
): Promise<typeof import("@/queries/identity-resolution")> {
  return {
    ...(await importOriginal()),
    useAttention,
    usePersonList,
    useAccountSources: () => ({ data: ["github", "gitlab"], isError: false }),
    useBindAccounts: () => ({ mutateAsync: workbench.bind }),
    useExcludeAccount: () => ({ mutateAsync: workbench.exclude }),
    useDetachAccount: () => ({ mutateAsync: vi.fn() }),
    usePersonAccounts: () => ({ data: undefined }),
    usePersonAccountsMany: () => ({ ready: true, failed: false, accounts: [], refetch: vi.fn() }),
    useMergePersons: () => ({ mutateAsync: vi.fn() }),
  } as unknown as typeof import("@/queries/identity-resolution");
}

export function virtualizerMock(shownRows: () => number = () => Number.POSITIVE_INFINITY) {
  return {
    useVirtualizer: ({ count, getItemKey }: { count: number; getItemKey: (index: number) => Key }) => ({
      getVirtualItems: () =>
        Array.from({ length: Math.min(count, shownRows()) }, (_, index) => ({
          index,
          key: getItemKey(index),
          start: index * 60,
        })),
      getTotalSize: () => count * 60,
      measureElement: vi.fn(),
    }),
  };
}
