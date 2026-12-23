import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";

import type { PauseCause } from "@/api/connector-health-client";

import { mocks, pane, row } from "./fixtures";

it.each([
  ["operator", "Paused by your operator. Ask them to resume it."],
  ["upgrade", "Paused during an upgrade. It resumes by itself."],
] satisfies [PauseCause, string][])(
  "disables the schedule and says why while the %s holds the pause",
  (cause, line) => {
    const schedule = mocks.query.data!.schedule;
    schedule.status = "paused";
    schedule.live!.suspended = true;
    render(pane({ ...row, status: { state: "paused", cause } }, false));

    expect(screen.getByText(line)).toBeVisible();
    expect(screen.getByText("Paused")).toBeVisible();
    for (const control of screen.getAllByRole("combobox"))
      expect(control).toBeDisabled();
    expect(
      screen.queryByRole("button", { name: "Reset to default" })
    ).toBeNull();
  }
);

it("keeps the schedule of an admin pause open to change and says that a pause is not applied yet", () => {
  const schedule = mocks.query.data!.schedule;
  schedule.status = "paused";
  schedule.live!.suspended = true;
  schedule.suspension = { manual: true, etag: '"suspend-1"', pending: true };
  render(pane({ ...row, status: { state: "paused", cause: "admin" } }));

  expect(screen.getByText("Paused by an admin.")).toBeVisible();
  expect(screen.getByText("The change takes effect soon.")).toBeVisible();
  expect(screen.getByRole("combobox", { name: "Runs" })).toBeEnabled();
});

it("holds no action of the row: no Edit, Pause or Resume in the card", () => {
  render(pane());

  expect(
    screen.queryByRole("button", { name: /Edit|Pause|Resume/ })
  ).toBeNull();
});
