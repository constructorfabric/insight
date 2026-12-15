import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = path.dirname(fileURLToPath(import.meta.url));

type Triple = [number, number, number];

function triple(version: string): Triple {
  const [major, minor, patch] = version.split(".").map(Number);
  if (
    major === undefined ||
    minor === undefined ||
    patch === undefined ||
    [major, minor, patch].some((part) => Number.isNaN(part))
  ) {
    throw new Error(`should reject: ${version}`);
  }
  return [major, minor, patch];
}

function cmp(left: Triple, right: Triple): number {
  for (let index = 0; index < 3; index += 1) {
    const delta = left[index] - right[index];
    if (delta !== 0) return delta;
  }
  return 0;
}

// INVARIANT: CVE-2026-118764 is >=7.0.0 <11.0.1. CVE-2026-140006 is >=7.4.0 <=11.0.7.
const advisories: {
  id: string;
  vulnerable: (version: string) => boolean;
}[] = [
  {
    id: "CVE-2026-118764",
    vulnerable: (version) =>
      cmp(triple(version), [7, 0, 0]) >= 0 &&
      cmp(triple(version), [11, 0, 1]) < 0,
  },
  {
    id: "CVE-2026-140006",
    vulnerable: (version) =>
      cmp(triple(version), [7, 4, 0]) >= 0 &&
      cmp(triple(version), [11, 0, 7]) <= 0,
  },
];

function resolvedMinimatch(lock: string): string[] {
  const found = new Set<string>();
  for (const match of lock.matchAll(/^ {2}minimatch@(\d+\.\d+\.\d+):$/gm)) {
    found.add(match[1]);
  }
  for (const match of lock.matchAll(/^\s+minimatch: (\d+\.\d+\.\d+)$/gm)) {
    found.add(match[1]);
  }
  return [...found].sort();
}

describe("frontend minimatch pin", () => {
  const lock = readFileSync(path.join(root, "pnpm-lock.yaml"), "utf8");
  const manifest = JSON.parse(
    readFileSync(path.join(root, "package.json"), "utf8"),
  ) as { pnpm: { overrides: Record<string, string> } };
  const resolved = resolvedMinimatch(lock);

  it.each(advisories)(
    "keeps every resolved minimatch release outside $id",
    ({ id, vulnerable }) => {
      const hit = resolved.filter(vulnerable);
      expect(hit, `should reject: ${id} ${hit.join(",")}`).toEqual([]);
    },
  );

  it("pins minimatch 10 to the 11.0.10 release already used by glob", () => {
    expect(manifest.pnpm.overrides["minimatch@10"]).toBe("11.0.10");
    expect(resolved).toContain("11.0.10");
    expect(resolved).not.toContain("10.2.6");
  });
});
