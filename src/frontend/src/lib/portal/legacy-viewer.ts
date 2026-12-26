import { getMe, listPeople } from "@/api/identity-client";
import { getViewerPersonId } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import type { LegacyViewer } from "@/lib/portal/legacy-paths";

const ROSTER_PAGE_SIZE = 500;

export async function legacyViewer(): Promise<LegacyViewer> {
  const personId = getViewerPersonId() ?? "";
  const [me, roster] = await Promise.all([readMe(), readRoster()]);
  const reader = normalizePersonId(personId);
  return {
    personId,
    hasReports:
      roster.failed ||
      roster.people.some(
        (person) => normalizePersonId(person.manager_person_id ?? "") === reader,
      ),
    isFlat: me?.visibility_policy === "flat",
  };
}

export async function visiblePersonIds(): Promise<ReadonlySet<string>> {
  const roster = await readRoster();
  return new Set(roster.people.map((person) => normalizePersonId(person.person_id)));
}

async function readMe() {
  try {
    return await getMe();
  } catch {
    return null;
  }
}

async function readRoster(): Promise<{
  people: Array<{ person_id: string; manager_person_id: string | null }>;
  failed: boolean;
}> {
  const people: Array<{ person_id: string; manager_person_id: string | null }> = [];
  const cursors = new Set<string>();
  let cursor: string | undefined;
  try {
    while (true) {
      const answered = await listPeople({ cursor, limit: ROSTER_PAGE_SIZE });
      people.push(...answered.items);
      const next = answered.next_cursor ?? undefined;
      if (!next) return { people, failed: false };
      if (cursors.has(next)) return { people, failed: false };
      cursors.add(next);
      cursor = next;
    }
  } catch {
    return { people, failed: true };
  }
}
