import { mocks, pane, pickTimePart, read, row } from "./fixtures";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";
import type { ConnectorHealth } from "@/api/connector-health-client";
import { ConnectorsApiError } from "@/api/connectors-client";

it("shows the coming runs in UTC and UTC-only exact attribution and badge tooltips", async () => {
  const schedule = mocks.query.data!.schedule;
  schedule.status = "applied";
  schedule.live!.crons = ["30 23 * * *"];
  schedule.requested!.updated_at = "2026-01-15T11:58:00Z";
  const { container } = render(pane());
  const times = screen
    .getByText("Next:")
    .parentElement!.querySelectorAll("time");
  expect(Array.from(times, (time) => time.textContent)).toEqual([
    "23:30",
    "Fri 23:30",
    "Sat 23:30",
  ]);
  expect(container.textContent).not.toMatch(/your time|01:30|13:58|14:00/);
  expect(screen.getByText("Saved by you at 11:58.")).toBeInTheDocument();
  const user = userEvent.setup();
  for (const [trigger, exact] of [
    [times[0], "23:30 UTC"],
    [screen.getByText("Set by admin"), "In use · as of 12:00"],
  ] as const) {
    await user.hover(trigger.closest("[tabindex]")!);
    const tooltip = await screen.findByRole("tooltip");
    expect(tooltip).toHaveTextContent(exact);
    expect(tooltip).not.toHaveTextContent(/your time|01:30|13:58|14:00/);
    await user.unhover(trigger.closest("[tabindex]")!);
  }
});

it("keeps the previewed runs and their exact tooltip in UTC", async () => {
  mocks.query.data!.schedule.requested!.crons = ["30 22 * * *"];
  const { container } = render(pane());
  await pickTimePart("Hour", "23");
  const times = screen
    .getByText("Next:")
    .parentElement!.querySelectorAll("time");
  expect(Array.from(times, (time) => time.textContent)).toEqual([
    "23:30",
    "Fri 23:30",
    "Sat 23:30",
  ]);
  expect(container.textContent).not.toMatch(/your time|01:30/);
  await userEvent.hover(times[0].closest("[tabindex]")!);
  expect(await screen.findByRole("tooltip")).toHaveTextContent("23:30 UTC");
  expect(screen.getByRole("tooltip")).not.toHaveTextContent(/your time|01:30/);
});

it("announces the next sync in UTC in both toast and live region", () => {
  const view = render(pane());
  const next = read();
  next.schedule.status = "applied";
  next.schedule.live!.crons = ["30 12 * * *"];
  mocks.query.data = next;
  view.rerender(pane());
  const message = "Schedule saved · next sync 12:30 UTC";
  expect(mocks.toast).toHaveBeenCalledExactlyOnceWith({
    type: "success",
    title: message,
  });
  expect(
    view.container.querySelector('[aria-live="polite"]')
  ).toHaveTextContent(message);
  expect(view.container.textContent).not.toMatch(/your time|14:30/);
});

it("announces a saved schedule without a next sync for a connector that fails because of its settings", () => {
  const failing = {
    ...row,
    status: { state: "failing", reason: "GitHub refused the credentials." },
    actions: ["pause"],
  } satisfies ConnectorHealth;
  const view = render(pane(failing));
  const next = read();
  next.schedule.status = "applied";
  mocks.query.data = next;
  view.rerender(pane(failing));

  expect(mocks.toast).toHaveBeenCalledExactlyOnceWith({
    type: "success",
    title: "Schedule saved",
  });
});

it("shows reconcile hints and their exact badge tooltip in UTC", async () => {
  mocks.query.data!.schedule.pending_reason = "awaiting_reconcile";
  mocks.query.data!.schedule.next_reconcile_at = "2026-01-15T12:15:00Z";
  const { container } = render(pane());
  expect(
    screen.getByText("The default schedule shows after 12:15.")
  ).toBeInTheDocument();
  await userEvent.hover(screen.getByText("Pending").closest("[tabindex]")!);
  expect(await screen.findByRole("tooltip")).toHaveTextContent(
    "The default schedule shows after 12:15 UTC."
  );
  expect(container.textContent).not.toMatch(/your time|14:15/);
  expect(screen.getByRole("tooltip")).not.toHaveTextContent(/your time|14:15/);
});

it("dates a conflict reload in UTC", async () => {
  mocks.query.data!.schedule.requested!.crons = ["0 * * * *"];
  const next = read();
  next.etag = '"3"';
  next.schedule.revision = 3;
  next.schedule.requested!.updated_at = "2026-01-14T12:29:34Z";
  mocks.query.refetch.mockResolvedValue({ data: next });
  mocks.save.mockRejectedValue(new ConnectorsApiError(412, null));
  const { container } = render(pane());
  fireEvent.change(screen.getByRole("spinbutton", { name: "Minute" }), {
    target: { value: "30" },
  });
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "You changed this schedule in another tab on 14 Jan 2026 · 12:29:34."
  );
  expect(container.textContent).not.toMatch(/your time|14:29/);
});

it("dates both the pane and badge attribution on another UTC day", async () => {
  const schedule = mocks.query.data!.schedule;
  schedule.status = "applied";
  schedule.requested!.updated_at = "2025-11-12T16:48:00Z";
  schedule.live!.crons = schedule.requested!.crons;
  schedule.live!.origin = "api";
  render(pane());

  const message = "Saved by you on 12 Nov 2025 · 16:48:00";
  expect(screen.getByText(`${message}.`)).toBeInTheDocument();
  await userEvent.hover(
    screen.getByText("Set by admin").closest("[tabindex]")!
  );
  expect(await screen.findByRole("tooltip")).toHaveTextContent(message);
});
