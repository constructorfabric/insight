import { render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { MetricResult } from "@/api/custom-client";
import { CustomBarChart } from "@/components/custom/custom-bar-chart";

// WORKAROUND: jsdom lays nothing out, so the chart container reports a fixed size.
class SizedObserver {
  private readonly callback: ResizeObserverCallback;

  constructor(callback: ResizeObserverCallback) {
    this.callback = callback;
  }

  observe(target: Element) {
    const contentRect = { width: 640, height: 320 } as DOMRectReadOnly;
    this.callback(
      [{ target, contentRect } as ResizeObserverEntry],
      this as unknown as ResizeObserver
    );
  }

  unobserve() {}

  disconnect() {}
}

beforeEach(() => vi.stubGlobal("ResizeObserver", SizedObserver));
afterEach(() => vi.unstubAllGlobals());

const CHARACTER_PX = 6.8;

function labelsOf(container: HTMLElement) {
  return [...container.querySelectorAll(".recharts-label-list text")]
    .map((label) => ({
      text: label.textContent ?? "",
      x: Number(label.getAttribute("x")),
    }))
    .filter((label) => label.text !== "")
    .sort((a, b) => a.x - b.x);
}

function stackedDays(count: number): MetricResult {
  const days = Array.from(
    { length: count },
    (_, index) => `d${String(index).padStart(2, "0")}`
  );
  return {
    columns: ["day", "outcome", "runs"],
    rows: days.flatMap((day, index) => [
      [day, "passed", 1000 + index * 20],
      [day, "failed", 800],
    ]),
  };
}

describe("CustomBarChart value labels", () => {
  it("thins the totals of 45 narrow stacks to every 2nd, 3rd... stack from the first, so no two labels touch", () => {
    const { container } = render(
      <CustomBarChart
        result={stackedDays(45)}
        x="day"
        y="runs"
        series="outcome"
        labels
      />
    );
    const labels = labelsOf(container);

    expect(labels.length).toBeGreaterThan(1);
    expect(labels.length).toBeLessThan(45);
    expect(labels[0].text).toBe("1.8K");
    const steps = labels
      .slice(1)
      .map((label, index) => label.x - labels[index].x);
    for (const step of steps) expect(step).toBeCloseTo(steps[0], 0);
    for (const [index, step] of steps.entries()) {
      const room =
        ((labels[index].text.length + labels[index + 1].text.length) *
          CHARACTER_PX) /
        2;
      expect(step, `labels ${index} and ${index + 1} touch`).toBeGreaterThan(
        room
      );
    }
  });

  it("labels every bar while each label fits its bar's band", () => {
    const { container } = render(
      <CustomBarChart
        result={stackedDays(5)}
        x="day"
        y="runs"
        series="outcome"
        labels
      />
    );

    expect(labelsOf(container).map((label) => label.text)).toEqual([
      "1.8K",
      "1.8K",
      "1.8K",
      "1.9K",
      "1.9K",
    ]);
  });
});
