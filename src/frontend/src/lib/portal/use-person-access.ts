import { useViewer } from "@/auth";
import { canSeePerson } from "@/lib/portal/page-access";
import { useVisibleRoster } from "@/queries/visible-roster";

export function usePersonAccess(personId: string): "wait" | "allow" | "deny" | "error" {
  const { personId: viewerId } = useViewer();
  const roster = useVisibleRoster(true);

  if (viewerId === null) return "wait";
  if (canSeePerson(viewerId, personId, [])) return "allow";
  if (roster.isPending) return "wait";
  if (roster.isError) return "error";
  const visible = roster.roster.map((person) => person.person_id);
  return canSeePerson(viewerId, personId, visible) ? "allow" : "deny";
}
