import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";

import { AppTooltips } from "@/test/tooltip";
import { ConnectorRunHistory } from "./connector-run-history";
import { asOf, running, waiting } from "./connector-run-history.fixture";

const history = (runs = [waiting, running]) => (
  <AppTooltips>
    <ConnectorRunHistory runs={runs} syncs={[]} asOf={asOf} limit={50} />
  </AppTooltips>
);

const rows = () =>
  within(screen.getByRole("table")).getAllByRole("row").slice(1);
const segments = () =>
  within(screen.getByRole("list", { name: /statuses/ })).getAllByRole("button");

it("selects running work before waits and finished runs and preserves a manual choice", async () => {
  const finished = (started_at: string) => ({
    sync_id: started_at,
    started_at,
    status: "succeeded",
    stages: [],
  });
  const runs = [
    waiting,
    finished("2026-01-15T11:20:00Z"),
    running,
    finished("2026-01-15T11:50:00Z"),
  ];
  const { rerender } = render(history(runs));
  const buttons = segments();
  const table = rows();
  for (const [index, time] of ["11:10", "11:40", "11:50", "11:20"].entries()) {
    expect(table[index]).toHaveTextContent(time);
    expect(buttons[index]).toHaveAccessibleName(new RegExp(time));
  }
  expect(table[0]).toHaveAttribute("data-state", "selected");
  expect(buttons[0]).toHaveAttribute("aria-pressed", "true");
  await userEvent.click(buttons[1]);
  rerender(history(runs.toReversed()));
  expect(rows()[1]).toHaveAttribute("data-state", "selected");
  expect(segments()[1]).toHaveAttribute("aria-pressed", "true");
});

it("marks only running rows and segments with the motion-safe indicator", () => {
  render(history());
  const selector = '[data-slot="running-sync-indicator"]';
  for (const [active, queued] of [rows(), segments()]) {
    expect(active.querySelector(selector)).toHaveClass(
      "motion-safe:animate-spin"
    );
    expect(queued.querySelector(selector)).toBeNull();
  }
});
