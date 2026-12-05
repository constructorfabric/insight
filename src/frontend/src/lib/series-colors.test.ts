import { describe, expect, it } from "vitest";

import { CHART_SLOTS, chartColor } from "@/lib/chart-palette";
import { BRAND_BY_SEED, seriesColors, slotsClearOf } from "@/lib/series-colors";

function familyOf(color: string | undefined) {
  return CHART_SLOTS.find((slot) => slot.color === color)?.family;
}

describe("seriesColors", () => {
  it("is deterministic regardless of duplicate seed inputs", () => {
    expect(seriesColors(["cursor", "claude_code", "cursor"])).toEqual(
      seriesColors(["claude_code", "cursor"])
    );
  });

  it("returns one color per unique seed", () => {
    expect(
      Object.keys(seriesColors(["cursor", "cursor", "codex"])).sort()
    ).toEqual(["codex", "cursor"]);
  });

  it("gives known tools their brand token", () => {
    const palette = seriesColors(["slack", "m365", "zoom", "zulip_proxy"]);
    expect(palette.slack).toBe("var(--brand-slack)");
    expect(palette.m365).toBe("var(--brand-m365)");
    expect(palette.zoom).toBe("var(--brand-zoom)");
    expect(palette.zulip_proxy).toBe("var(--brand-zulip)");
  });

  it("assigns chart tokens to unknown seeds in sorted order", () => {
    const palette = seriesColors(["beta", "alpha"]);
    expect(palette.alpha).toBe(chartColor(0));
    expect(palette.beta).toBe(chartColor(1));
  });

  it("does not skip chart slots for brand-mapped seeds", () => {
    const palette = seriesColors(["slack", "unknown_tool"]);
    expect(palette.slack).toBe("var(--brand-slack)");
    expect(palette.unknown_tool).toBe(chartColor(0));
  });

  it("keeps meeting kinds apart from the Zoom brand blue", () => {
    const kinds = [
      "teams_scheduled",
      "teams_adhoc",
      "teams_other",
      "teams_call",
    ];
    const palette = seriesColors(["zoom", ...kinds]);
    const colors = Object.values(palette);

    expect(new Set(colors).size).toBe(colors.length);
    for (const kind of kinds) {
      expect(familyOf(palette[kind]), kind).not.toBe("blue");
    }
  });

  it.each([...BRAND_BY_SEED.keys()])(
    "gives no unknown seed the hue family of brand %s",
    (brand) => {
      const unknown = ["u1", "u2", "u3", "u4", "u5", "u6"];
      const palette = seriesColors([brand, ...unknown]);
      const brandFamily = BRAND_BY_SEED.get(brand)!.family;

      for (const seed of unknown) {
        expect(familyOf(palette[seed]), `${brand} vs ${seed}`).not.toBe(
          brandFamily
        );
      }
    }
  );

  it("keeps the slots outside the taken families", () => {
    const clear = slotsClearOf(new Set(["blue", "red"]));

    expect(clear.length).toBeGreaterThan(0);
    expect(clear.map((slot) => slot.family)).not.toContain("blue");
    expect(clear.map((slot) => slot.family)).not.toContain("red");
  });

  it("falls back to every slot when brands take every family", () => {
    const everyFamily = new Set(CHART_SLOTS.map((slot) => slot.family));
    expect(slotsClearOf(everyFamily)).toEqual(CHART_SLOTS);
  });

  it("cycles chart tokens past twelve unknown seeds", () => {
    const seeds = [
      "a",
      "b",
      "c",
      "d",
      "e",
      "f",
      "g",
      "h",
      "i",
      "j",
      "k",
      "l",
      "m",
    ];
    const palette = seriesColors(seeds);
    expect(palette.a).toBe(chartColor(0));
    expect(palette.l).toBe("var(--chart-12)");
    expect(palette.m).toBe(chartColor(0));
  });

  it("treats prototype-member seeds as unknown, never as brand colors", () => {
    const palette = seriesColors(["__proto__", "constructor"]);
    expect(palette["__proto__"]).toBe(chartColor(0));
    expect(palette["constructor"]).toBe(chartColor(1));
  });
});
