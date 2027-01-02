import type { ScoreList } from "@/api/scoring-client";

export function roleChoices(shown: ScoreList, visibleSet: ScoreList | null): ScoreList["roles"] {
  const held = new Set<string>();

  for (const person of visibleSet?.people ?? []) {
    if (person.main_role) held.add(person.main_role.id);
  }

  if (shown.role) held.add(shown.role.id);

  return shown.roles.filter((role) => held.has(role.id));
}
