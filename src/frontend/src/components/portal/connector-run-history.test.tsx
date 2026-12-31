import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";

import { AppTooltips } from "@/test/tooltip";
import { ConnectorRunHistory } from "./connector-run-history";
import {
  asOf,
  running,
  waiting,
  withdrawn,
} from "./connector-run-history.fixture";

const history = (runs = [waiting, running]) => (
  <AppTooltips>
    <ConnectorRunHistory runs={runs} syncs={[]} asOf={asOf} limit={50} />
  </AppTooltips>
);

const rows = () =>
  within(screen.getByRole("table")).getAllByRole("row").slice(1);
const bars = () =>
  within(screen.getByRole("list", { name: /statuses/ })).getAllByRole("button");
const segments = () => bars().toReversed();

it.each([
  ["starting", "bronze", null],
  ["queued", "transform-legacy", "lock"],
  ["queued", "bronze", "placement"],
  ["checking_start", "bronze", null],
  ["cancelling", "bronze", null],
] as const)(
  "keeps the %s holder at %s above the connection wait",
  (status, stage, kind) => {
    const holder = {
      ...running,
      status,
      stages: [
        {
          stage,
          status,
          attempt: 1,
          queued_at: running.started_at,
          waits: kind ? [{ kind, started_at: running.started_at }] : [],
        },
      ],
    };
    render(history([waiting, holder]));
    expect(within(rows()[0]).getByRole("button")).toHaveTextContent("11:10:00");
    expect(rows()[0]).toHaveAttribute("data-state", "selected");
    expect(segments()[0]).toHaveAccessibleName(/11:10:00/);
    expect(segments()[0]).toHaveAttribute("aria-pressed", "true");
  }
);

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
    expect(buttons[index]).toHaveAccessibleName(expect.stringContaining(time));
  }
  expect(table[0]).toHaveAttribute("data-state", "selected");
  expect(buttons[0]).toHaveAttribute("aria-pressed", "true");
  await userEvent.click(buttons[1]);
  rerender(history(runs.toReversed()));
  expect(rows()[1]).toHaveAttribute("data-state", "selected");
  expect(segments()[1]).toHaveAttribute("aria-pressed", "true");
});

it.each([
  ["load", "failed", "Failed", "Sync failed", true],
  ["load", "unknown", "State unknown", "State unknown", false],
  ["run", "failed", "Failed", "Failed", true],
  ["run", "unknown", "Unknown", "Unknown", false],
])(
  "shows a badge for a selected %s only when it has a result: %s",
  (kind, status, text, name, badge) => {
    const record = { status, started_at: running.started_at };
    render(
      <AppTooltips>
        <ConnectorRunHistory
          runs={kind === "run" ? [{ ...record, sync_id: "1", stages: [] }] : []}
          syncs={kind === "load" ? [{ ...record, job_id: "1" }] : []}
          asOf={asOf}
          limit={50}
        />
      </AppTooltips>
    );

    const selected = screen.getByRole("region", { name: "Selected run" });
    for (const place of [selected, rows()[0]])
      expect(within(place).getByText(text).className.includes("variant")).toBe(
        badge
      );
    expect(segments()[0]).toHaveAccessibleName(
      `15 Jan 2026 · 11:10:00 · ${name}`
    );
  }
);

it("marks only running rows and segments with the motion-safe indicator", () => {
  render(history());
  const selector = '[data-slot="running-sync-indicator"]';
  const bar = bars().at(-1)!;
  expect(bar).toHaveAccessibleName(/11:10:00/);
  expect(bar.firstElementChild).toHaveClass("h-3");
  expect(bar.querySelector(selector)).toHaveClass("size-2.5");
  for (const [active, queued] of [rows(), segments()]) {
    expect(active.querySelector(selector)).toHaveClass(
      "motion-safe:animate-spin"
    );
    expect(queued.querySelector(selector)).toBeNull();
  }
});

it("includes the holder date across UTC midnight in the row and selected run", async () => {
  const lock = {
    kind: "connection" as const,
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

it("lists a repeated scheduler reason once behind the withdrawal summary", async () => {
  render(history([withdrawn]));
  const steps = within(screen.getByRole("list", { name: "Run steps (UTC)" }));
  const summary = steps.getByText(
    "Load cancelled 8 times: no room on a node. Sent again."
  );
  const reason = steps.getByText(/Insufficient memory/);
  expect(reason).not.toBeVisible();
  await userEvent.click(summary);
  expect(reason).toBeVisible();
});

it("collapses the scheduler reasons when another run opens and keeps them open on refresh", async () => {
  const other = {
    ...withdrawn,
    sync_id: "other",
    started_at: "2026-01-15T06:00:00Z",
  };
  const { rerender } = render(history([withdrawn, other]));
  const reason = () => screen.getByText(/Insufficient memory/);
  await userEvent.click(screen.getByText(/Load cancelled 8 times/));
  rerender(history([{ ...withdrawn }, other]));
  expect(reason()).toBeVisible();
  await userEvent.click(segments()[1]);
  expect(segments()[1]).toHaveAttribute("aria-pressed", "true");
  expect(reason()).not.toBeVisible();
});
