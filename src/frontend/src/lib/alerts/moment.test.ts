import { describe, expect, it } from "vitest";

import { momentParts, momentText, momentToWrite } from "./moment";

describe("momentParts", () => {
  it.each([
    ["2026-10-01T09:30:00Z", { day: "2026-10-01", time: "09:30" }],
    ["2026-10-01T22:30:15.500Z", { day: "2026-10-01", time: "22:30" }],
    ["2026-10-01T23:30:00-05:00", { day: "2026-10-02", time: "04:30" }],
    ["2026-10-01T01:00:00+14:00", { day: "2026-09-30", time: "11:00" }],
    ["2026-10-01", undefined],
    ["soon", undefined],
    [42, undefined],
  ])("reads %j as its UTC day and minute", (value, parts) => {
    expect(momentParts(value), JSON.stringify(value)).toEqual(parts);
  });
});

describe("momentText", () => {
  it("writes a day and time back as an RFC 3339 UTC timestamp", () => {
    expect(momentText("2026-10-15", "07:05")).toBe("2026-10-15T07:05:00Z");
    expect(momentParts(momentText("2026-10-15", "07:05"))).toEqual({
      day: "2026-10-15",
      time: "07:05",
    });
  });
});

describe("momentToWrite", () => {
  it.each([
    ["2026-10-15", "07:05", "2026-10-15T07:05:00Z"],
    ["", "07:05", null],
    ["2026-10-15", "", null],
    ["2026-10-15", "07:0", null],
    ["2026-10-15", "24:00", null],
  ])(
    "writes a moment only once a day is picked and the time is whole: %j %j",
    (day, time, written) => {
      expect(momentToWrite(day, time), `${day} ${time}`).toBe(written);
    }
  );
});
