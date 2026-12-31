import { pickPreset } from "./preset";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, vi } from "vitest";
import type {
  ConnectorHealth,
  ScheduleRead,
} from "@/api/connector-health-client";
import { restoreRealTimers } from "@/test/real-timers";

const mocks = vi.hoisted(() => ({
  query: {
    data: undefined as ScheduleRead | undefined,
    isPending: false,
    isError: false,
    dataUpdatedAt: 0,
    refetch: vi.fn(),
  },
  save: vi.fn(),
  suspend: vi.fn(),
  resetSuspension: vi.fn(),
  suspension: {
    isPending: false,
    isError: false,
    isRefused: false,
    error: null as Error | null,
    submittedAt: 0,
    variables: undefined as { suspended: boolean; etag: string } | undefined,
  },
  write: { isPending: false },
  toast: vi.fn(),
}));
vi.mock("@/queries/connector-schedule-author", () => ({
  useConnectorScheduleAuthor: (personId: string | undefined) =>
    personId === "00000000-0000-4000-8000-000000000001"
      ? "you"
      : "another admin",
}));
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: mocks.toast },
}));
vi.mock("@/queries/connector-health", () => ({
  useConnectorSchedule: () => mocks.query,
  useConnectorScheduleSuspension: () => ({
    ...mocks.suspension,
    mutate: mocks.suspend,
    reset: mocks.resetSuspension,
  }),
  useWriteConnectorSchedule: () => ({
    ...mocks.write,
    mutateAsync: mocks.save,
  }),
}));
vi.mock("@/queries/identity-me", () => ({
  useMe: () => ({
    data: { person_id: "00000000-0000-4000-8000-000000000001" },
  }),
}));

import { ConnectorSchedulePane } from "../connector-schedule-pane";
import { AppTooltips } from "@/test/tooltip";

export const row: ConnectorHealth = {
  connector: "example-tracker",
  title: "Example Tracker",
  source_id: "main",
  configured: true,
  schedule: {
    crons: ["0 3 * * *"],
    timezone: "UTC",
    origin: "default",
    suspended: false,
  },
};
export const NOW = "2026-01-15T12:00:00Z";

export function read(): ScheduleRead {
  return {
    etag: '"2"',
    schedule: {
      connector: row.connector,
      source_id: "main",
      revision: 2,
      live: {
        ...row.schedule!,
        origin: "default",
        observed_at: NOW,
        suspension_etag: '"suspend-current"',
      },
      requested: {
        crons: ["0 6 * * *"],
        updated_at: NOW,
        updated_by: "00000000-0000-4000-8000-000000000001",
      },
      status: "pending",
      actions: ["sync_now", "pause"],
    },
  };
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  mocks.query.data = read();
  mocks.query.isError = false;
  mocks.query.isPending = false;
  mocks.query.dataUpdatedAt = 0;
  mocks.query.refetch.mockReset();
  mocks.save.mockReset();
  mocks.suspend.mockReset();
  mocks.resetSuspension.mockReset();
  mocks.suspension.isPending = false;
  mocks.suspension.isError = false;
  mocks.suspension.isRefused = false;
  mocks.suspension.error = null;
  mocks.suspension.submittedAt = 0;
  mocks.suspension.variables = undefined;
  mocks.write.isPending = false;
  mocks.toast.mockReset();
});

afterEach(restoreRealTimers);

export function pane(instance = row) {
  return (
    <AppTooltips>
      <ConnectorSchedulePane row={instance} polling={false} />
    </AppTooltips>
  );
}

export async function editCustom(text = "0 7 * * *") {
  await userEvent.click(screen.getByRole("button", { name: "Edit" }));
  await pickPreset("custom");
  const field = screen.getByRole("textbox", { name: "Cron expression 1" });
  await userEvent.clear(field);
  await userEvent.type(field, text);
  return field;
}

export { mocks };

export async function pickTimePart(label: "Hour" | "Minute", value: string) {
  await userEvent.click(screen.getByRole("combobox", { name: label }));
  await userEvent.click(await screen.findByRole("option", { name: value }));
}

export async function pickTime(value: string) {
  const [hour, minute] = value.split(":");
  await pickTimePart("Hour", hour);
  await pickTimePart("Minute", minute);
}
