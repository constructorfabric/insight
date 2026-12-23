// @vitest-environment jsdom
import { render, screen, within } from "@testing-library/react";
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
  configured: true,
  source_id: "main",
  schedule: { crons: ["0 6 * * *"], suspended: false },
  status: { state: "working" },
  actions: ["sync_now", "pause"],
};
const paused: ConnectorHealth = {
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
    render(<ConnectorSyncAction row={row} />, { wrapper: AppTooltips });

    await userEvent.click(screen.getByRole("button", { name: "Sync now" }));

    expect(mutation.mutate).not.toHaveBeenCalled();
    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByText(/example-tracker \/ main/)).toBeInTheDocument();
    await userEvent.click(dialog.getByRole("button", { name: "Sync now" }));

    expect(mutation.mutate).toHaveBeenCalledWith(
      { kind: "start", requestId: expect.any(String) },
      expect.objectContaining({ onSuccess: expect.any(Function) })
    );
  });

  it("disables start when the schedule is paused", () => {
    render(<ConnectorSyncAction row={paused} />, { wrapper: AppTooltips });

    expect(screen.getByRole("button", { name: "Sync now" })).toBeDisabled();
  });

  it("disables start when the service does not list sync now", () => {
    const checking: ConnectorHealth = {
      ...row,
      status: { state: "checking" },
      actions: ["pause"],
    };
    render(<ConnectorSyncAction row={checking} />, { wrapper: AppTooltips });

    expect(screen.getByRole("button", { name: "Sync now" })).toBeDisabled();
  });

  it("cancels the visible active run even when the schedule is paused", async () => {
    render(<ConnectorSyncAction row={paused} run={active} />, {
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
    const { rerender } = render(
      <ConnectorSyncAction row={row} run={active} />,
      { wrapper: AppTooltips }
    );
    await userEvent.click(screen.getByRole("button", { name: "Cancel sync" }));
    rerender(
      <ConnectorSyncAction row={row} run={{ ...active, sync_id: "new-run" }} />
    );

    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByRole("button", { name: "Cancel sync" })).toBeDisabled();
    expect(mutation.mutate).not.toHaveBeenCalled();
  });

  it("disables the action while cancellation is confirmed", () => {
    render(
      <ConnectorSyncAction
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
