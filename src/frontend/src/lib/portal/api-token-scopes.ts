export const TOKEN_SCOPES = [
  "v3:api",
  "v3:mcp",
  "v3:data-write",
  "sql:read",
] as const;

export type TokenScope = (typeof TOKEN_SCOPES)[number];

const SCOPE_KEYS: Record<TokenScope, string> = {
  "v3:api": "v3_api",
  "v3:mcp": "v3_mcp",
  "v3:data-write": "v3_data_write",
  "sql:read": "sql_read",
};

export function scopeKey(scope: TokenScope): string {
  return SCOPE_KEYS[scope];
}

export function isTokenScope(value: string): value is TokenScope {
  return (TOKEN_SCOPES as readonly string[]).includes(value);
}

export function inCatalogueOrder(scopes: Iterable<string>): TokenScope[] {
  const held = new Set(scopes);
  return TOKEN_SCOPES.filter((scope) => held.has(scope));
}
