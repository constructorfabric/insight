import { normalizePersonId } from "@/lib/metrics/entity";

export function canSeePerson(
  viewerId: string,
  targetId: string,
  visibleIds: readonly string[],
): boolean {
  const viewer = normalizePersonId(viewerId);
  const target = normalizePersonId(targetId);
  if (!viewer || !target) return false;
  if (viewer === target) return true;
  return visibleIds.some((id) => normalizePersonId(id) === target);
}
