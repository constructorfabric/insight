import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { expect, it } from "vitest";

const KIT = path.resolve(
  import.meta.dirname,
  "../../node_modules/@gears-frontx/ui-kit/dist"
);

// INVARIANT: below this contrast ratio a loading placeholder does not read against the surface under it.
const VISIBLE_CONTRAST = 1.1;
const WCAG_NON_TEXT_CONTRAST = 3;
const WCAG_TEXT_CONTRAST = 4.5;

const SURFACES = ["--card", "--background"];

const HEX_DECLARATION = /(?<![\w-])(--[\w-]+):\s*(#[0-9a-fA-F]{6})\s*;/g;
const PRESSED_RULE = /\[data-pressed\][^{]*\{([^}]*)\}/g;
const FILL_TOKEN = /(?:^|;)background-color:var\((--[\w-]+)\)/;
const LABEL_TOKEN = /(?:^|;)color:var\((--[\w-]+)\)/;

const theme = readFileSync(path.join(KIT, "theme.css"), "utf8");

const valuesOf = (token: string) =>
  [...theme.matchAll(HEX_DECLARATION)]
    .filter((match) => match[1] === token)
    .map((match) => match[2].toLowerCase());

const tokenOf = (declarations: string, declaration: RegExp) =>
  String(declaration.exec(declarations)?.[1]);

function readChunk(component: string): string {
  const folder = path.join(KIT, "chunks", "components", component);
  const name = readdirSync(folder).find(
    (file) => file.startsWith(`${component}.`) && file.endsWith(".css")
  );
  return readFileSync(path.join(folder, String(name)), "utf8");
}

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

function expectContrast(
  paint: string[],
  against: string[],
  floor: number,
  label: string
) {
  expect(against.length).toBeGreaterThan(1);
  expect(paint).toHaveLength(against.length);
  paint.forEach((value, block) => {
    expect(
      contrast(value, against[block]),
      `${label}: ${value} on ${against[block]}, theme block ${block}`
    ).toBeGreaterThanOrEqual(floor);
  });
}

it("paints the kit skeleton so it stands out from a card and from the page, in the light and the dark theme", () => {
  const paint = valuesOf(tokenOf(readChunk("skeleton"), FILL_TOKEN));

  for (const surface of SURFACES) {
    expectContrast(
      paint,
      valuesOf(surface),
      VISIBLE_CONTRAST,
      `skeleton on ${surface}`
    );
  }
});

it("fills a pressed toggle so it stands out from a card and from the page, with a readable label, in the light and the dark theme", () => {
  const pressed = [...readChunk("toggle").matchAll(PRESSED_RULE)].map(
    (match) => match[1]
  );
  expect(pressed.length).toBeGreaterThan(0);

  for (const declarations of pressed) {
    const fill = valuesOf(tokenOf(declarations, FILL_TOKEN));
    const label = valuesOf(tokenOf(declarations, LABEL_TOKEN));

    for (const surface of SURFACES) {
      expectContrast(
        fill,
        valuesOf(surface),
        WCAG_NON_TEXT_CONTRAST,
        `pressed fill on ${surface}`
      );
    }
    expectContrast(
      label,
      fill,
      WCAG_TEXT_CONTRAST,
      "pressed label on its fill"
    );
  }
});
