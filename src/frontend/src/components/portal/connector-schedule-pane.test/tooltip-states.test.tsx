import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";

import type {
  ConnectorSchedule,
  InheritedSchedule,
} from "@/api/connector-health-client";

import { mocks, pane, read } from "./fixtures";

const requested = read().schedule.requested!;
const live = {
  ...read().schedule.live!,
  crons: ["0 3 * * *", "0 15 * * *"],
  observed_at: "2026-01-15T00:19:00Z",
};
const deployment = {
  crons: ["0 2 * * *"],
  origin: "descriptor",
} satisfies InheritedSchedule;
const running =
  "In use · as of 00:19 Every day at 03:00; every day at 15:00 UTC";
const nextCheck = "2026-01-15T12:15:00Z";

it.each<{
  badge: string;
  name: string;
  schedule?: Partial<ConnectorSchedule>;
  status: string;
  rows: string[];
}>([
  {
    name: "Default",
    badge: "Default",
    schedule: {
      status: "inherited",
      requested: null,
      inherited: { crons: live.crons, origin: "annotation" },
    },
    status: "Your operator set this schedule.",
    rows: [running],
  },
  {
    name: "Set by admin",
    badge: "Set by admin",
    schedule: {
      status: "applied",
      requested: { ...requested, crons: live.crons },
      inherited: deployment,
    },
    status: "Saved by you at 12:00 UTC.",
    rows: [running, "Default · connector default Every day at 02:00 UTC"],
  },
  {
    name: "pending saved schedule",
    badge: "Pending",
    schedule: { pending_reason: "different_schedule" },
    status: `Starts by 12:15 UTC.`,
    rows: ["New · saved by you at 12:00 Every day at 06:00 UTC", running],
  },
  {
    name: "pending reset with identical crons",
    badge: "Pending",
    schedule: {
      pending_reason: "different_schedule",
      requested: { ...requested, crons: [] },
      inherited: { crons: [...live.crons].reverse(), origin: "annotation" },
    },
    status: `Starts by 12:15 UTC.`,
    rows: [
      "New · set by your operator Every day at 15:00; every day at 03:00 UTC",
      running,
    ],
  },
  {
    name: "pending deployment change without a request",
    badge: "Pending",
    schedule: {
      pending_reason: "different_schedule",
      next_reconcile_at: null,
      requested: null,
      inherited: { crons: ["0 0 * * *"], origin: "default" },
    },
    status: `Takes effect after the next check.`,
    rows: ["New · built-in default Every day at 00:00 UTC", running],
  },
  {
    name: "awaiting reconciliation",
    badge: "Pending",
    schedule: { pending_reason: "awaiting_reconcile", requested: null },
    status: "The default schedule shows after 12:15 UTC.",
    rows: [running],
  },
  {
    name: "a live observation from another day in a named timezone",
    badge: "Pending",
    schedule: {
      pending_reason: "awaiting_reconcile",
      requested: null,
      live: {
        ...live,
        observed_at: "2026-01-12T00:19:00Z",
        timezone: "Europe/Sofia",
      },
    },
    status: "The default schedule shows after 12:15 UTC.",
    rows: [
      "In use · as of 12 Jan 2026 · 00:19:00 Every day at 03:00; every day at 15:00 Europe/Sofia",
    ],
  },
  {
    name: "a live observation from another year with server time",
    badge: "Pending",
    schedule: {
      pending_reason: "awaiting_reconcile",
      requested: null,
      live: {
        ...live,
        observed_at: "2025-11-12T00:19:00Z",
        timezone: null,
      },
    },
    status: "The default schedule shows after 12:15 UTC.",
    rows: [
      "In use · as of 12 Nov 2025 · 00:19:00 Every day at 03:00; every day at 15:00 server time",
    ],
  },
  {
    name: "Not scheduled yet with a saved target",
    badge: "Not scheduled yet",
    schedule: {
      pending_reason: "no_cronworkflow",
      live: null,
      requested: { ...requested, updated_at: "2026-01-14T23:43:00Z" },
    },
    status: "Starts by 12:15 UTC. No sync runs until then.",
    rows: [
      "New · saved by you on 14 Jan 2026 · 23:43:00 Every day at 06:00 UTC",
    ],
  },
  {
    name: "Not scheduled yet without a saved target",
    badge: "Not scheduled yet",
    schedule: {
      pending_reason: "no_cronworkflow",
      live: null,
      requested: null,
    },
    status: "Starts by 12:15 UTC. No sync runs until then.",
    rows: [],
  },
  {
    name: "applied without a live observation",
    badge: "Set by admin",
    schedule: { status: "applied", live: null, inherited: deployment },
    status: "Saved by you at 12:00 UTC. The schedule in use is not known yet.",
    rows: ["Default · connector default Every day at 02:00 UTC"],
  },
  {
    name: "Paused",
    badge: "Paused",
    schedule: { status: "paused" },
    status: "No sync runs while the schedule is paused.",
    rows: [],
  },
  {
    name: "Unknown",
    badge: "Unknown",
    schedule: { status: null, read_error: "Could not read the sync job." },
    status: "The schedule in use cannot be read now.",
    rows: [],
  },
  {
    name: "Not loaded",
    badge: "Not loaded",
    status: "The schedule has not been loaded yet.",
    rows: [],
  },
])("renders the status and schedule rows for $name", async (test) => {
  if (test.schedule) {
    Object.assign(mocks.query.data!.schedule, {
      live,
      next_reconcile_at: nextCheck,
      ...test.schedule,
    });
  } else {
    mocks.query.data = undefined;
    mocks.query.isError = true;
  }

  render(pane());
  await userEvent.hover(screen.getByText(test.badge).closest("[tabindex]")!);

  const tooltip = await screen.findByRole("tooltip");
  expect(tooltip.querySelector("p")?.textContent).toBe(test.status);
  const rows = within(tooltip).queryAllByRole("listitem");
  expect(rows.map((row) => row.textContent)).toEqual(test.rows);
});

it.each<{
  name: string;
  inherited: InheritedSchedule | null;
  status?: string;
  rows: string[];
}>([
  {
    name: "a known target",
    inherited: { crons: ["0 0 * * *"], origin: "api" },
    status: undefined,
    rows: ["New · set by an admin Every day at 00:00 UTC"],
  },
  {
    name: "an unknown target",
    inherited: null,
    status: "The default schedule shows after 12:15 UTC.",
    rows: [],
  },
])("renders the editor reset tooltip for $name", async (test) => {
  mocks.query.data!.schedule.inherited = test.inherited;
  mocks.query.data!.schedule.next_reconcile_at = nextCheck;
  render(pane());

  await userEvent.click(screen.getByRole("button", { name: "Edit" }));
  const reset = screen.getByRole("button", { name: "Reset to default" });
  await userEvent.hover(reset.closest("[tabindex]")!);

  const tooltip = await screen.findByRole("tooltip");
  expect(tooltip.querySelector("p")?.textContent).toBe(test.status);
  expect(
    within(tooltip)
      .queryAllByRole("listitem")
      .map((row) => row.textContent)
  ).toEqual(test.rows);
});
