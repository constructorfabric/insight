export interface InsightRelease {
  version: string;
  build: string;
}

const RELEASE_URL = "/release/release.json";

export async function fetchRelease(): Promise<InsightRelease | null> {
  const res = await fetch(RELEASE_URL, {
    headers: { Accept: "application/json" },
  });
  if (!res.ok) return null;

  const body: unknown = await res.json().catch(() => null);
  return parseRelease(body);
}

function parseRelease(body: unknown): InsightRelease | null {
  if (typeof body !== "object" || body === null) return null;

  const { version, build } = body as Record<string, unknown>;
  if (!isFilled(version) || !isFilled(build)) return null;
  return { version, build };
}

function isFilled(value: unknown): value is string {
  return typeof value === "string" && value.trim() !== "";
}
