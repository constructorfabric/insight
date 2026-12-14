import { describe, expect, it } from "vitest";

import type { ApiTokenEntry } from "@/api/api-tokens-client";

import {
  customDateBounds,
  customDateRange,
  lifetimeDays,
  tokenStanding,
  type LifetimeChoice,
} from "./api-token-lifetime";

const NOW = new Date(2026, 11, 4, 10, 0, 0);

function entry(overrides: Partial<ApiTokenEntry>): ApiTokenEntry {
  return {
    token_id: "t-1",
    label: "laptop",
    hint: "iapi_v1_…k3Fq",
    scopes: ["sql:read"],
    created_at: "2026-11-01T10:00:00Z",
    expires_at: "2027-11-01T10:00:00Z",
    ...overrides,
  };
}

function inDays(days: number): string {
  return new Date(NOW.getTime() + days * 86_400_000).toISOString();
}

describe("customDateBounds", () => {
  it("offers dates from tomorrow to one year ahead", () => {
    expect(customDateBounds(NOW)).toEqual({
      min: "2026-12-05",
      max: "2027-12-04",
    });
  });
});

describe("customDateRange", () => {
  it("starts tomorrow and ends one year ahead, in local days", () => {
    expect(customDateRange(NOW)).toEqual({
      first: new Date(2026, 11, 5),
      last: new Date(2027, 11, 4),
    });
  });
});

describe("lifetimeDays", () => {
  it.each<[LifetimeChoice, number | null]>([
    [{ kind: "preset", days: 7 }, 7],
    [{ kind: "preset", days: 365 }, 365],
    [{ kind: "custom", date: "2026-12-05" }, 1],
    [{ kind: "custom", date: "2026-12-11" }, 7],
    [{ kind: "custom", date: "2027-12-04" }, 365],
    [{ kind: "custom", date: "2026-12-04" }, null],
    [{ kind: "custom", date: "2027-12-05" }, null],
    [{ kind: "custom", date: "" }, null],
    [{ kind: "custom", date: "2027-02-30" }, null],
  ])(
    "sends whole days up to the chosen date, 1 to 365: %j",
    (choice, expected) => {
      expect(lifetimeDays(choice, NOW), `should give ${expected}`).toBe(
        expected
      );
    }
  );
});

describe("tokenStanding", () => {
  it.each<[Partial<ApiTokenEntry>, ReturnType<typeof tokenStanding>]>([
    [{ expires_at: inDays(30) }, { kind: "active" }],
    [{ expires_at: inDays(7) }, { kind: "expiring", days: 7 }],
    [{ expires_at: inDays(0.5) }, { kind: "expiring", days: 1 }],
    [{ expires_at: inDays(0) }, { kind: "expired" }],
    [{ expires_at: inDays(-1) }, { kind: "expired" }],
  ])(
    "warns only in the last seven days of a token: %j",
    (overrides, expected) => {
      expect(tokenStanding(entry(overrides), NOW)).toEqual(expected);
    }
  );
});
