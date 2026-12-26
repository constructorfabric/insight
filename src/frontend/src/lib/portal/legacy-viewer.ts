import { getMe, listPeople } from "@/api/identity-client";
import { getViewerPersonId } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import type { LegacyViewer } from "@/lib/portal/legacy-paths";

const ROSTER_PAGE_SIZE = 500;

export async function legacyViewer(): Promise<LegacyViewer> {
  const personId = getViewerPersonId() ?? "";
  const [me, roster] = await Promise.all([getMe(), readRoster()]);
  const reader = normalizePersonId(personId);
  return {
    personId,
    hasReports: roster.some(
      (person) => normalizePersonId(person.manager_person_id ?? "") === reader,
    ),
    isFlat: me.visibility_policy === "flat",
  };
}

export async function visiblePersonIds(): Promise<ReadonlySet<string> | undefined> {
  try {
    const roster = await readRoster();
    return new Set(roster.map((person) => normalizePersonId(person.person_id)));
  } catch {
    return undefined;
  }
}

async function readRoster(): Promise<
  Array<{ person_id: string; manager_person_id: string | null }>
> {
  const people: Array<{ person_id: string; manager_person_id: string | null }> = [];
  const cursors = new Set<string>();
  let cursor: string | undefined;
  while (true) {
    const answered = await listPeople({ cursor, limit: ROSTER_PAGE_SIZE });
    people.push(...answered.items);
    const next = answered.next_cursor ?? undefined;
    if (!next) return people;
    if (cursors.has(next)) return people;
    cursors.add(next);
    cursor = next;
  }
}
