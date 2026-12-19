import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";

import { ConnectorsApiError } from "@/api/connectors-client";

import { mocks, pane, read, row } from "./fixtures";

it("uses the observed schedule state to offer pause and resume", async () => {
  const view = render(pane());
  await userEvent.click(screen.getByRole("button", { name: "Pause schedule" }));
  expect(mocks.suspend).toHaveBeenLastCalledWith({
    suspended: true,
    etag: '"suspend-current"',
  });

  const paused = read();
  paused.schedule.live!.suspended = true;
  paused.schedule.live!.suspension_etag = '"suspend-paused"';
  paused.schedule.status = "paused";
  paused.schedule.actions = ["resume"];
  mocks.query.data = paused;
  view.rerender(pane());
  await userEvent.click(
    screen.getByRole("button", { name: "Resume schedule" })
  );
  expect(mocks.suspend).toHaveBeenLastCalledWith({
    suspended: false,
    etag: '"suspend-paused"',
  });
});

it("shows an unconfirmed change and lets the admin retry", async () => {
  mocks.suspension.isError = true;
  render(pane());
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Could not confirm the schedule change."
  );
  expect(screen.getByRole("button", { name: "Pause schedule" })).toBeEnabled();
});

it("keeps the control disabled while a change is outstanding", () => {
  mocks.suspension.isPending = true;
  render(pane());
  expect(screen.getByRole("button", { name: "Pause schedule" })).toBeDisabled();
});

it("does not offer to pause an instance without a live job", () => {
  const unavailable = read();
  unavailable.schedule.live = null;
  unavailable.schedule.actions = [];
  mocks.query.data = unavailable;
  render(pane());
  expect(screen.queryByRole("button", { name: "Pause schedule" })).toBeNull();
});

it("clears the error after confirmation and does not show it after a later resume", () => {
  mocks.resetSuspension.mockImplementationOnce(() => {
    mocks.suspension.isError = false;
  });
  mocks.suspension.isError = true;
  mocks.suspension.variables = { suspended: true, etag: '"suspend-current"' };
  mocks.suspension.submittedAt = 1;
  const view = render(pane());
  expect(screen.getByRole("alert")).toHaveTextContent("Could not confirm");
  expect(screen.getByRole("button", { name: "Pause schedule" })).toBeDisabled();
  const paused = read();
  paused.schedule.live!.suspended = true;
  paused.schedule.live!.suspension_etag = '"suspend-confirmed"';
  paused.schedule.status = "paused";
  paused.schedule.actions = ["resume"];
  mocks.query.data = paused;
  mocks.query.dataUpdatedAt = 2;
  view.rerender(pane());
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByRole("button", { name: "Resume schedule" })).toBeEnabled();
  expect(mocks.resetSuspension).toHaveBeenCalledOnce();
  mocks.query.data = read();
  mocks.query.dataUpdatedAt = 3;
  view.rerender(pane());
  expect(screen.queryByRole("alert")).toBeNull();
});

it("shows a conflict even when the current job is already paused", () => {
  const paused = read();
  paused.schedule.live!.suspended = true;
  paused.schedule.status = "paused";
  mocks.query.data = paused;
  mocks.query.dataUpdatedAt = 2;
  mocks.suspension.isError = true;
  mocks.suspension.isRefused = true;
  mocks.suspension.error = new ConnectorsApiError(412, null);
  mocks.suspension.variables = { suspended: true, etag: '"suspend-current"' };
  mocks.suspension.submittedAt = 1;
  render(pane());
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Someone changed the manual pause."
  );
});

it("shows the saved manual choice separately from the effective upgrade pause", async () => {
  const paused = read();
  paused.schedule.live!.suspended = true;
  paused.schedule.status = "paused";
  paused.schedule.instance_status = { state: "paused", cause: "upgrade" };
  paused.schedule.actions = ["pause"];
  paused.schedule.suspension = {
    manual: false,
    etag: '"suspend-manual-choice"',
    pending: true,
  };
  mocks.query.data = paused;
  render(pane({ ...row, status: { state: "paused", cause: "upgrade" } }));

  expect(
    screen.getByText("Paused during an upgrade. It resumes by itself.")
  ).toBeVisible();
  expect(
    screen.getByText("Waiting for the schedule to apply the change.")
  ).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Pause schedule" }));
  expect(mocks.suspend).toHaveBeenLastCalledWith({
    suspended: true,
    etag: '"suspend-manual-choice"',
  });
});

it("says what the served status says about a pause, in one line", () => {
  const paused = read();
  paused.schedule.live!.suspended = true;
  paused.schedule.status = "paused";
  paused.schedule.instance_status = { state: "paused", cause: "operator" };
  paused.schedule.suspension = {
    manual: true,
    etag: '"suspend-operator"',
    pending: false,
  };
  mocks.query.data = paused;
  render(pane({ ...row, status: { state: "paused", cause: "operator" } }));

  expect(
    screen.getByText("Paused by your operator. Ask them to resume it.")
  ).toBeVisible();
  expect(screen.getByText("Paused")).toBeVisible();
  expect(screen.queryByText(/Manual pause|Paused by an admin/)).toBeNull();
});

it("offers only the schedule action that the service lists", () => {
  const listed = read();
  listed.schedule.actions = ["resume"];
  mocks.query.data = listed;
  const view = render(pane());
  expect(
    screen.getByRole("button", { name: "Resume schedule" })
  ).toBeEnabled();
  expect(screen.queryByRole("button", { name: "Pause schedule" })).toBeNull();

  const unread = read();
  unread.schedule.actions = null;
  mocks.query.data = unread;
  view.rerender(pane());
  expect(screen.queryByRole("button", { name: "Pause schedule" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Resume schedule" })).toBeNull();
});
