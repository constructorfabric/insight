export const SCOPES = ["review", "find"] as const;

export type Scope = (typeof SCOPES)[number];

export const DEFAULT_SCOPE: Scope = "review";

const LEGACY_SCOPES: ReadonlyMap<string, Scope> = new Map([
  ["queue", "review"],
  ["person", "find"],
  ["people", "find"],
  ["accounts", "find"],
]);

export function parseScope(scope: string | undefined): Scope | undefined {
  if (scope === undefined) return DEFAULT_SCOPE;
  return SCOPES.find((known) => known === scope) ?? LEGACY_SCOPES.get(scope);
}
