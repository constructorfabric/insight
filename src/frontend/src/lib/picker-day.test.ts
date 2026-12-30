import { afterEach, describe, expect, it } from "vitest";

import { pickedDay, pickerDate } from "./picker-day";

const ZONE = process.env.TZ;

afterEach(() => {
  process.env.TZ = ZONE;
});

describe("the picked day", () => {
  it.each([
    ["UTC", 0],
    ["Pacific/Kiritimati", -840],
    ["Pacific/Pago_Pago", 660],
    ["America/Los_Angeles", 480],
    ["Asia/Kolkata", -330],
  ])("never shifts in %s", (zone, offset) => {
    process.env.TZ = zone;
    expect(new Date(2026, 0, 1).getTimezoneOffset(), `${zone} in force`).toBe(
      offset
    );

    for (const day of [
      "2026-03-08",
      "2026-10-01",
      "2026-12-31",
      "2026-01-01",
    ]) {
      const picked = pickerDate(day);
      expect(picked?.getDate(), `${zone}: ${day}`).toBe(Number(day.slice(8)));
      expect(pickedDay(picked as Date), `${zone}: ${day}`).toBe(day);
    }
  });
});
