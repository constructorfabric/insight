import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));

import type { ConnectorInstance } from "@/api/connector-instances-client";
import type { ConnectorRow } from "@/lib/portal/connector-rows";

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
        entry={undefined}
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
