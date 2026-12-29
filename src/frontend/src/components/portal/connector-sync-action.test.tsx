// @vitest-environment jsdom
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  ConnectorHealth,
  ConnectorRun,
} from "@/api/connector-health-client";
import { AppTooltips } from "@/test/tooltip";
import { ConnectorSyncAction } from "./connector-sync-action";

const mutation = vi.hoisted(() => ({
  mutate: vi.fn(),
  reset: vi.fn(),
  isPending: false,
}));
vi.mock("@/queries/connector-health", () => ({
  useConnectorSyncAction: () => mutation,
}));

const row: ConnectorHealth = {
  connector: "example-tracker",
  title: "Example Tracker",
  display_name: "Example Lab",
  read_only: false,
  configured: true,
  source_id: "main",
  schedule: { crons: ["0 6 * * *"], suspended: false },
  condition: { connection: { state: "confirmed" }, pause: null },
  actions: ["sync_now", "pause"],
};
const paused: ConnectorHealth = {
  ...row,
  schedule: { crons: ["0 6 * * *"], suspended: true },
  condition: { connection: { state: "confirmed" }, pause: "admin" },
  actions: ["resume"],
};
const active: ConnectorRun = {
  sync_id: "example-run",
  status: "queued",
  started_at: "2026-01-15T12:00:00.000Z",
  stages: [],
};

const checking: ConnectorHealth = {
  ...row,
  condition: { connection: { state: "checking" } },
  actions: ["pause"],
};
const failed: ConnectorHealth = {
  ...row,
  condition: { connection: { state: "failed", reason: "It is refused." } },
  actions: ["pause"],
};
const onEdit = vi.fn();

const actionFor = (target: ConnectorHealth, run?: ConnectorRun) => (
  <ConnectorSyncAction row={target} run={run} onEdit={onEdit} />
);

beforeEach(() => {
  mutation.mutate.mockClear();
  mutation.isPending = false;
  onEdit.mockClear();
});

describe("connector sync actions", () => {
  it("starts a sync when the connection is ready", async () => {
    render(actionFor(row), { wrapper: AppTooltips });

    await userEvent.click(screen.getByRole("button", { name: "Sync now" }));

    expect(mutation.mutate).not.toHaveBeenCalled();
    const dialog = within(screen.getByRole("dialog"));
    expect(
      dialog.getByText(/Example Tracker · Example Lab/)
    ).toBeInTheDocument();
    await userEvent.click(dialog.getByRole("button", { name: "Sync now" }));

    expect(mutation.mutate).toHaveBeenCalledWith(
      { kind: "start", requestId: expect.any(String) },
      expect.objectContaining({ onSuccess: expect.any(Function) })
    );
  });

  it.each([
    ["checking", checking, "Available after the connection check."],
    ["paused", paused, "Resume the schedule to start a sync."],
    [
      "failed, and the admin cannot edit it",
      { ...failed, read_only: true },
      "This connection is unavailable for sync.",
    ],
    [
      "failed, and it comes with another connector",
      { ...failed, included_with: "example-main" },
      "This connection is unavailable for sync.",
    ],
  ])(
    "disables start and says why when it is %s",
    async (_state, target, why) => {
      render(actionFor(target), { wrapper: AppTooltips });

      const button = screen.getByRole("button", { name: "Sync now" });
      expect(button).toBeDisabled();
      await userEvent.tab();
      expect(await screen.findByText(why)).toBeVisible();
    }
  );

  it("tells assistive technology the name and the reason of a disabled Sync now", async () => {
    render(actionFor(checking), { wrapper: AppTooltips });

    await userEvent.tab();

    await waitFor(() =>
      expect(document.activeElement).toHaveAccessibleDescription(
        "Available after the connection check."
      )
    );
    expect(
      within(document.activeElement as HTMLElement).getByRole("button", {
        name: "Sync now",
      })
    ).toBeDisabled();
  });

  it("offers Edit when the connection failed", async () => {
    render(actionFor(failed), { wrapper: AppTooltips });

    expect(screen.queryByRole("button", { name: "Sync now" })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Edit" }));

    expect(onEdit).toHaveBeenCalledOnce();
  });

  it("offers Cancel sync while a sync runs on a failed connection", () => {
    render(actionFor(failed, active), { wrapper: AppTooltips });

    expect(screen.getByRole("button", { name: "Cancel sync" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
  });

  it("returns the focus to its button when the dialog closes", async () => {
    render(actionFor(row), { wrapper: AppTooltips });
    const button = screen.getByRole("button", { name: "Sync now" });

    await userEvent.click(button);
    await userEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" })
    );

    await waitFor(() => expect(button).toHaveFocus());
  });

  it("cancels the visible active run even when the schedule is paused", async () => {
    render(actionFor(paused, active), {
      wrapper: AppTooltips,
    });

    await userEvent.click(screen.getByRole("button", { name: "Cancel sync" }));

    expect(mutation.mutate).not.toHaveBeenCalled();
    const dialog = within(screen.getByRole("dialog"));
    await userEvent.click(dialog.getByRole("button", { name: "Cancel sync" }));

    expect(mutation.mutate).toHaveBeenCalledWith(
      {
        kind: "cancel",
        runId: "example-run",
        executionStartedAt: active.started_at,
      },
      expect.objectContaining({ onSuccess: expect.any(Function) })
    );
  });

  it("disables confirmation if a different run becomes active", async () => {
    const { rerender } = render(actionFor(row, active), {
      wrapper: AppTooltips,
    });
    await userEvent.click(screen.getByRole("button", { name: "Cancel sync" }));
    rerender(actionFor(row, { ...active, sync_id: "new-run" }));

    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByRole("button", { name: "Cancel sync" })).toBeDisabled();
    expect(mutation.mutate).not.toHaveBeenCalled();
  });

  it("disables the action while cancellation is confirmed", () => {
    render(actionFor(row, { ...active, status: "cancelling" }), {
      wrapper: AppTooltips,
    });

    expect(screen.getByRole("button", { name: "Cancel sync" })).toHaveAttribute(
      "aria-disabled",
      "true"
    );
  });
});
