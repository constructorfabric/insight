import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import { RangePicker } from "./range-picker";

const meta: Meta<typeof RangePicker> = {
  title: "Custom/RangePicker",
  component: RangePicker,
  args: {
    offered: ["PDC", "P7D", "P30D"],
    selected: "P30D",
    onSelect: fn(),
  },
  decorators: [
    (Story) => (
      <div className="bg-background p-2">
        <Story />
      </div>
    ),
  ],
};
export default meta;

type Story = StoryObj<typeof RangePicker>;

const WCAG_NON_TEXT_CONTRAST = 3;

function paintedBackground(element: Element | null): string {
  for (let node = element; node; node = node.parentElement) {
    const color = getComputedStyle(node).backgroundColor;
    if (color !== "rgba(0, 0, 0, 0)") return color;
  }
  return "rgba(0, 0, 0, 0)";
}

function luminance(rgb: string): number {
  const [r, g, b] = (rgb.match(/\d+(\.\d+)?/g) ?? []).map((value) => {
    const channel = Number(value) / 255;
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

export const Default: Story = {};

export const TestSelectedRangeStandsOut: Story = {
  tags: ["test"],
  play: async ({ canvasElement }) => {
    const items = [
      ...canvasElement.querySelectorAll<HTMLElement>("[aria-pressed]"),
    ];
    const selected = items.filter(
      (item) => item.getAttribute("aria-pressed") === "true"
    );

    await expect(selected).toHaveLength(1);
    const fill = paintedBackground(selected[0]!);
    for (const item of items.filter((i) => i !== selected[0])) {
      await expect(
        contrast(fill, paintedBackground(item))
      ).toBeGreaterThanOrEqual(WCAG_NON_TEXT_CONTRAST);
    }
  },
};
