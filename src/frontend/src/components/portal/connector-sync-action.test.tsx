// @vitest-environment jsdom
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ConnectorRun } from "@/api/connector-health-client";
import type { ConnectorRow } from "@/lib/portal/connector-rows";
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

const row: ConnectorRow = {
  connector: "example-tracker",
  configured: true,
  source_id: "main",
  schedule: { crons: ["0 6 * * *"], suspended: false },
  status: { state: "working" },
  actions: ["sync_now", "pause"],
  title: "Example Tracker",
  name: "Main",
  instance: null,
  includedWith: null,
};
const paused: ConnectorRow = {
  ...row,
  schedule: { crons: ["0 6 * * *"], suspended: true },
  status: { state: "paused", cause: "admin" },
  actions: ["resume"],
};
const active: ConnectorRun = {
  sync_id: "example-run",
  status: "queued",
  started_at: "2026-01-15T12:00:00.000Z",
  stages: [],
};

beforeEach(() => mutation.mutate.mockClear());

describe("connector sync actions", () => {
  it("starts a sync when the connection is ready", async () => {
    render(<ConnectorSyncAction startable row={row} />, {
      wrapper: AppTooltips,
    });

    await userEvent.click(screen.getByRole("button", { name: "Sync now" }));

    expect(mutation.mutate).not.toHaveBeenCalled();
    const dialog = within(screen.getByRole("dialog"));
    expect(
      dialog.getByText(
        "Start a sync outside the schedule for Example Tracker · Main."
      )
    ).toBeInTheDocument();
    await userEvent.click(dialog.getByRole("button", { name: "Sync now" }));

    expect(mutation.mutate).toHaveBeenCalledWith(
      { kind: "start", requestId: expect.any(String) },
      expect.objectContaining({ onSuccess: expect.any(Function) })
    );
  });

  it("offers no start that the status refuses", () => {
    render(<ConnectorSyncAction startable={false} row={row} />, {
      wrapper: AppTooltips,
    });

    expect(screen.queryByRole("button", { name: "Sync now" })).toBeNull();
  });

  it("cancels the visible active run even when the schedule is paused", async () => {
    render(<ConnectorSyncAction startable row={paused} run={active} />, {
      wrapper: AppTooltips,
    });

    await userEvent.click(screen.getByRole("button", { name: "Cancel sync" }));

    expect(mutation.mutate).not.toHaveBeenCalled();
    const dialog = within(screen.getByRole("dialog"));
    expect(
      dialog.getByRole("button", { name: "Keep syncing" })
    ).toBeInTheDocument();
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

  it("keeps its question until the dialog is gone", async () => {
    const finished = Promise.withResolvers<void>();
    Element.prototype.getAnimations = () =>
      [{ finished: finished.promise }] as unknown as Animation[];
    try {
      render(<ConnectorSyncAction startable row={row} run={active} />, {
        wrapper: AppTooltips,
      });
      await userEvent.click(
        screen.getByRole("button", { name: "Cancel sync" })
      );
      const dialog = screen.getByRole("dialog", { name: "Cancel this sync?" });
      await userEvent.click(
        within(dialog).getByRole("button", { name: "Keep syncing" })
      );

      expect(dialog).toBeInTheDocument();
      expect(dialog).toHaveAccessibleName("Cancel this sync?");
      expect(within(dialog).getByText("Keep syncing")).toBeInTheDocument();
    } finally {
      finished.resolve();
      Reflect.deleteProperty(Element.prototype, "getAnimations");
    }
  });

  it("disables confirmation if a different run becomes active", async () => {
    const { rerender } = render(
      <ConnectorSyncAction startable row={row} run={active} />,
      { wrapper: AppTooltips }
    );
    await userEvent.click(screen.getByRole("button", { name: "Cancel sync" }));
    rerender(
      <ConnectorSyncAction
        startable
        row={row}
        run={{ ...active, sync_id: "new-run" }}
      />
    );

    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByRole("button", { name: "Cancel sync" })).toBeDisabled();
    expect(mutation.mutate).not.toHaveBeenCalled();
  });

  it("disables the action while cancellation is confirmed", () => {
    render(
      <ConnectorSyncAction
        startable
        row={row}
        run={{ ...active, status: "cancelling" }}
      />,
      {
        wrapper: AppTooltips,
      }
    );

    expect(screen.getByRole("button", { name: "Cancel sync" })).toBeDisabled();
  });
});
