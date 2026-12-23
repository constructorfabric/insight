import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ putSuspension: vi.fn(), toast: vi.fn() }));
vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: mocks.toast },
}));
vi.mock("@/api/connector-health-client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/api/connector-health-client")>()),
  getConnectorSchedule: async () => ({
    etag: '"1"',
    schedule: {
      connector: "example",
      source_id: "example-a",
      revision: 1,
      requested: null,
      status: "inherited",
      live: null,
      suspension: { manual: false, etag: '"suspend-1"', pending: false },
    },
  }),
  putConnectorScheduleSuspension: mocks.putSuspension,
}));

import type { ConnectorInstance } from "@/api/connector-instances-client";
import type { ConnectorRow } from "@/lib/portal/connector-rows";

import { ConnectorsApiError } from "@/api/connectors-client";

import { ConnectorRowMenu } from "./row-menu";

const INSTANCE: ConnectorInstance = {
  connector: "example",
  source_id: "example-a",
  display_name: "A",
  managed_by: "connectors-api",
  read_only: false,
  revision: "7",
  fields: {},
  secret_fields: {},
  bundled: [],
  status: { state: "checking" },
  actions: [],
  created_by: null,
  created_at: null,
  updated_by: null,
  updated_at: null,
};

const ROW: ConnectorRow = {
  connector: "example",
  source_id: "example-a",
  configured: true,
  status: INSTANCE.status,
  actions: [],
  title: "Example",
  name: "A",
  instance: INSTANCE,
  includedWith: null,
};

it("shows Remove alone with no separator above it", async () => {
  const user = userEvent.setup();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ConnectorRowMenu
        row={ROW}
        offered={{
          syncNow: false,
          suspension: null,
          edit: false,
          remove: true,
          editAfterFailure: false,
        }}
        onEdit={vi.fn()}
        onRemove={vi.fn()}
      />
    </QueryClientProvider>
  );

  await user.click(screen.getByRole("button", { name: /More actions/ }));
  const menu = await screen.findByRole("menu");

  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((item) => item.textContent)
  ).toEqual(["Remove"]);
  expect(within(menu).queryByRole("separator")).not.toBeInTheDocument();
});

it("says that a pause was refused and leaves the menu ready to try again", async () => {
  const user = userEvent.setup();
  mocks.putSuspension.mockRejectedValue(new ConnectorsApiError(412, null));
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ConnectorRowMenu
        row={ROW}
        offered={{
          syncNow: true,
          suspension: "pause",
          edit: false,
          remove: false,
          editAfterFailure: false,
        }}
        onEdit={vi.fn()}
        onRemove={vi.fn()}
      />
    </QueryClientProvider>
  );

  await user.click(screen.getByRole("button", { name: /More actions/ }));
  await user.click(
    await screen.findByRole("menuitem", { name: "Pause schedule" })
  );

  await waitFor(() =>
    expect(mocks.toast).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error" })
    )
  );
  expect(mocks.putSuspension).toHaveBeenCalledWith(
    expect.objectContaining({ source_id: "example-a" }),
    '"suspend-1"',
    true
  );
});
