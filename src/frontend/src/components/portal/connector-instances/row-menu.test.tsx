import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

import type { ConnectorHealth } from "@/api/connector-health-client";

import { ConnectorRowMenu } from "./row-menu";

const ROW: ConnectorHealth = {
  connector: "example",
  title: "Example",
  source_id: "example-a",
  display_name: "A",
  read_only: false,
  configured: true,
};

const menuFor = (row: ConnectorHealth) => (
  <ConnectorRowMenu row={row} onEdit={vi.fn()} onRemove={vi.fn()} />
);

it("offers Edit and Remove, and nothing else", async () => {
  render(menuFor(ROW));

  await userEvent.click(
    screen.getByRole("button", { name: "More actions for Example · A" })
  );
  const menu = await screen.findByRole("menu");

  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((item) => item.textContent)
  ).toEqual(["Edit", "Remove"]);
});

it.each([
  ["an operator's row", { read_only: true }],
  ["an included row", { included_with: "example-main" }],
  ["a row that is not in the instance list", { read_only: undefined }],
])("shows no menu on %s", (_row, over) => {
  render(menuFor({ ...ROW, ...over }));

  expect(screen.queryByRole("button")).toBeNull();
});
