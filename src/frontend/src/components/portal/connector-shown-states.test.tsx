import { readFileSync } from "node:fs";
import { join } from "node:path";

import { render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";

import type { ConnectorHealth } from "@/api/connector-health-client";

interface Case {
  name: string;
  checked_at: string | null;
  row: Omit<ConnectorHealth, "title">;
  shown: keyof typeof CHIP;
}

const CHIP = {
  never_synced: { tone: ["idle"], text: /^Never synced$/ },
  failed: { tone: ["failing"], text: /failed|incomplete/i },
  synced: {
    tone: ["ok", "active", "unknown", "idle"],
    text: /^(?!never synced|no longer configured)(?!.*(failed|incomplete))/i,
  },
  not_configured: { tone: ["idle"], text: /^No longer configured$/ },
};
const CASES = JSON.parse(
  readFileSync(
    join(
      __dirname,
      "../../../../../tests/fixtures/connector-shown-states.json"
    ),
    "utf8"
  )
) as Case[];

const summary = vi.hoisted(() => ({ data: undefined as unknown }));
vi.mock("@/queries/connector-health", () => ({
  useConnectorHealth: () => ({ ...summary, isPending: false, isError: false }),
  useConnectorSyncs: () => ({ data: undefined, isPending: true }),
  useConnectorSchedule: () => ({ data: undefined, isPending: true }),
  useWriteConnectorSchedule: () => ({ mutateAsync: vi.fn() }),
  useConnectorScheduleSuspension: () => ({ isPending: false, isError: false }),
}));
vi.mock("@/queries/connector-instances", () => ({
  useConnectorInstanceSaving: () => false,
}));
vi.mock("@/queries/identity-me", () => ({ useMe: () => ({}) }));

import { ConnectorHealthPane } from "./connector-health";

it.each(CASES.map((entry) => [entry.name, entry] as const))(
  "shows the state that the service ranked: %s",
  (_name, { row, checked_at, shown }) => {
    summary.data = {
      as_of: "2026-01-15T12:00:00Z",
      checked_at,
      history_available: true,
      connectors: [{ title: "Example", ...row }],
    };
    render(<ConnectorHealthPane />);

    const cells = screen.getByText("Example").closest("tr")!.cells;
    const chip = cells[3].querySelector<HTMLElement>("[data-tone]")!;
    expect(CHIP[shown].tone).toContain(chip.dataset.tone);
    expect(chip.textContent).toMatch(CHIP[shown].text);
  }
);
