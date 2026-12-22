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

it.each([
  ["starting", "bronze"],
  ["queued", "transform-legacy"],
  ["queued", "bronze"],
  ["checking_start", "bronze"],
  ["cancelling", "bronze"],
])("keeps the %s holder at %s above the connection wait", (status, stage) => {
  const kind = stage === "bronze" ? ("placement" as const) : ("lock" as const);
  const holder = {
    ...running,
    status,
    stages: [
      {
        stage,
        status,
        attempt: 1,
        queued_at: running.started_at,
        waits:
          status === "queued" ? [{ kind, started_at: running.started_at }] : [],
      },
    ],
  };
  render(history([waiting, holder]));
  expect(within(rows()[0]).getByRole("button")).toHaveTextContent("11:10:00");
  expect(rows()[0]).toHaveAttribute("data-state", "selected");
  expect(segments()[0]).toHaveAccessibleName(/11:10:00/);
  expect(segments()[0]).toHaveAttribute("aria-pressed", "true");
});

it("keeps a seven-hour connection wait neutral", () => {
  render(
    <AppTooltips>
      <ConnectorRunHistory
        runs={[waiting]}
        syncs={[]}
        limit={50}
        asOf="2026-01-15T18:40:00Z"
      />
    </AppTooltips>
  );
  expect(segments()[0]).toHaveAccessibleName("15 Jan 2026 · 11:40:00 · Queued");
  expect(segments()[0].firstElementChild).toHaveClass("bg-muted-foreground");
});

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

it("includes the holder date across UTC midnight in the row and selected run", async () => {
  const lock = {
    kind: "lock" as const,
    started_at: waiting.started_at,
    holder_started_at: "2026-01-15T00:30:00+02:00",
  };
  const next = {
    ...waiting,
    stages: [{ ...waiting.stages[0], waits: [lock] }],
  };
  render(history([next]));
  const text = "after 14 Jan · 22:30:00";
  const hint = within(rows()[0]).getByText(text);
  const selected = screen.getByRole("region", { name: "Selected run" });
  expect(within(selected).getByText(text)).toBeVisible();
  await userEvent.hover(hint);
  expect(await screen.findByRole("tooltip")).toHaveTextContent(
    "Waiting for the sync that started at 14 Jan 2026 · 22:30:00 UTC"
  );
});

it("selects the queued row from its hint and shows the tooltip on focus", async () => {
  const user = userEvent.setup();
  render(history());
  const queued = rows()[1];
  const hint = within(queued).getByText("after 11:10:00");
  within(queued).getByRole("button").focus();
  await user.tab();
  expect(await screen.findByRole("tooltip")).toHaveTextContent(
    "15 Jan 2026 · 11:10:00 UTC"
  );
  await user.click(hint);
  expect(queued).toHaveAttribute("data-state", "selected");
  expect(segments()[1]).toHaveAttribute("aria-pressed", "true");
});

it("separates the initial wait from duration and names the holder in UTC", async () => {
  render(history([{ ...waiting, duration_ms: 1_200_000 }, running]));
  const [active, queued] = rows();
  expect(within(queued).getAllByRole("cell")[2]).toHaveTextContent(
    "Queued 20m 0s"
  );
  expect(active).toHaveTextContent("45m 0s so far");
  const reason =
    "Waiting for the sync that started at 15 Jan 2026 · 11:10:00 UTC";
  const hint = within(queued).getByText("after 11:10:00");
  expect(hint).toHaveClass("whitespace-nowrap");
  expect(queued).not.toHaveTextContent(reason);
  await userEvent.hover(hint);
  expect(await screen.findByRole("tooltip")).toHaveTextContent(reason);
  await userEvent.unhover(hint);

  await userEvent.click(segments()[1]);
  const selected = screen.getByRole("region", { name: "Selected run" });
  expect(within(selected).getAllByText(/20m 0s/)).toHaveLength(1);
  expect(selected).not.toHaveTextContent("so far");
  expect(within(selected).getByText("after 11:10:00")).toBeVisible();
  expect(selected).not.toHaveTextContent(/Waiting/);
  const steps = within(selected).getByRole("list", { name: "Run steps (UTC)" });
  expect(within(steps).getByRole("listitem")).toHaveTextContent("Queued20m 0s");
  expect(steps).not.toHaveTextContent("Bronze");
});
