import { getMe } from "@/api/identity-client";
import { getViewerPersonId } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import type { LegacyViewer } from "@/lib/portal/legacy-paths";
import { collectRoster } from "@/queries/visible-roster";

export async function legacyViewer(): Promise<LegacyViewer> {
  const personId = getViewerPersonId() ?? "";
  const [me, roster] = await Promise.all([getMe(), collectRoster()]);
  const reader = normalizePersonId(personId);
  return {
    personId,
    hasReports: roster.some(
      (person) => normalizePersonId(person.manager_person_id ?? "") === reader,
    ),
    isFlat: me.visibility_policy === "flat",
  };
}
