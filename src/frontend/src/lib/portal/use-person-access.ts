import { useViewer } from "@/auth";
import { canSeePerson } from "@/lib/portal/page-access";
import { useVisibleRoster } from "@/queries/visible-roster";

export function usePersonAccess(personId: string): "wait" | "allow" | "deny" {
  const { personId: viewerId } = useViewer();
  const roster = useVisibleRoster(true);

  if (!viewerId || roster.isPending) return "wait";
  const visible = roster.roster.map((person) => person.person_id);
  return canSeePerson(viewerId, personId, visible) ? "allow" : "deny";
}
