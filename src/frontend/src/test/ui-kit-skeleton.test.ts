import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { expect, it } from "vitest";

const KIT = path.resolve(
  import.meta.dirname,
  "../../node_modules/@gears-frontx/ui-kit/dist"
);

// INVARIANT: below this contrast ratio a loading placeholder does not read against the surface under it.
const VISIBLE_CONTRAST = 1.1;

const HEX_DECLARATION = /(?<![\w-])(--[\w-]+):\s*(#[0-9a-fA-F]{6})\s*;/g;

const valuesOf = (theme: string, token: string) =>
  [...theme.matchAll(HEX_DECLARATION)]
    .filter((match) => match[1] === token)
    .map((match) => match[2].toLowerCase());

function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const channel = Number.parseInt(hex.slice(at, at + 2), 16) / 255;
    return channel <= 0.04045
      ? channel / 12.92
      : ((channel + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light + 0.05) / (dark + 0.05);
}

it("paints the kit skeleton so it stands out from a card and from the page, in the light and the dark theme", () => {
  const theme = readFileSync(path.join(KIT, "theme.css"), "utf8");
  const chunk = readdirSync(path.join(KIT, "chunks")).find((name) =>
    /^skeleton\..+\.css$/.test(name)
  );
  const skeleton = readFileSync(
    path.join(KIT, "chunks", String(chunk)),
    "utf8"
  );
  const painted = /background-color:var\((--[\w-]+)\)/.exec(skeleton)?.[1];
  const paint = valuesOf(theme, String(painted));

  for (const surface of ["--card", "--background"]) {
    const under = valuesOf(theme, surface);

    expect(under.length).toBeGreaterThan(1);
    expect(paint).toHaveLength(under.length);
    paint.forEach((value, block) => {
      expect(
        contrast(value, under[block]),
        `${value} on ${surface} ${under[block]}, theme block ${block}`
      ).toBeGreaterThanOrEqual(VISIBLE_CONTRAST);
    });
  }
});
