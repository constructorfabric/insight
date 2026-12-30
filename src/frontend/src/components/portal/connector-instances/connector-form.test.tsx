import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { setupServer } from "msw/node";
import { afterAll, beforeAll, expect, it, vi } from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({
  fetchWithAuth: (input: string, init?: RequestInit) =>
    fetch(new URL(input, window.location.origin), init),
}));
vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));

import { Dialog, DialogContent } from "@gears-frontx/ui-kit";
import type { CatalogEntry } from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";

import { ConnectorForm } from "./connector-form";

const ENTRY: CatalogEntry = {
  name: "example",
  title: "Example",
  area: "git",
  schedule: [],
  ui_supported: true,
  bundled_connectors: [],
  fields: [
    {
      key: "rules",
      title: "Rules",
      type: "array",
      items: "string",
      format: "regex",
      multiline: true,
      required: true,
      secret: false,
      credential_route: false,
    },
  ],
};
const PROBLEM = "Item 2: Enter a valid regular expression.";
const sent = vi.fn();
const server = setupServer(
  http.get(`*${CONNECTORS_BASE}/connectors`, () =>
    HttpResponse.json({ instances: [] })
  ),
  http.post(`*${CONNECTORS_BASE}/connectors`, async ({ request }) => {
    sent(await request.json());
    return HttpResponse.json(
      {
        context: {
          field_violations: [{ field: "rules", description: PROBLEM }],
        },
      },
      { status: 400 }
    );
  })
);
beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
afterAll(() => server.close());

it("moves to a refused list of many lines and names the bad item under it", async () => {
  const user = userEvent.setup();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Dialog open>
        <DialogContent>
          <ConnectorForm
            entry={ENTRY}
            onSaved={vi.fn()}
            onCancel={vi.fn()}
            onUnsavedChange={vi.fn()}
          />
        </DialogContent>
      </Dialog>
    </QueryClientProvider>
  );
  const rules = screen.getByRole("textbox", { name: /^Rules/ });
  await user.type(rules, "^a{Enter}b({Enter}");
  await user.type(screen.getByLabelText(/^Name/), "Example Corp");
  await user.click(screen.getByRole("button", { name: "Save" }));

  await waitFor(() => expect(rules).toHaveFocus());
  expect(sent).toHaveBeenCalledWith(
    expect.objectContaining({ fields: { rules: ["^a", "b("] } })
  );
  expect(rules).toHaveAccessibleDescription(
    `Enter one value per line. ${PROBLEM}`
  );
});
