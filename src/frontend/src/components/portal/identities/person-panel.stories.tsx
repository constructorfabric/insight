import type { Meta, StoryObj } from "@storybook/react-vite";
import { http, HttpResponse } from "msw";

import { authStore } from "@/auth/auth-store";
import { PersonPanel } from "@/components/portal/identities/person-panel";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { makeSession } from "@/test/session";

const PERSON = "01900000-0000-7000-8000-0000000000a0";
const VIEWER = "01900000-0000-7000-8000-0000000000f0";
const TENANT = "01900000-0000-7000-8000-000000000001";

const handlers = [
  http.get("*/api/identity/v1/me", () =>
    HttpResponse.json({
      person_id: VIEWER,
      insight_tenant_id: TENANT,
      roles: [{ role_id: ADMIN_ROLE_ID, name: "admin" }],
    }),
  ),
  http.get("*/api/identity/v1/person-roles", () =>
    HttpResponse.json({ items: [], next_cursor: null }),
  ),
  http.get("*/api/identity/v1/resolution/persons/*/accounts", () =>
    HttpResponse.json({
      person_id: PERSON,
      accounts: [
        {
          source: "github",
          source_id: "s1",
          account_id: "ann-gh",
          email: "ann@example.com",
          username: "annlee",
          bound_by_operator: false,
        },
        {
          source: "zoom",
          source_id: "s2",
          account_id: "zm-9",
          email: "ann@example.com",
          username: null,
          bound_by_operator: true,
        },
      ],
    }),
  ),
];

const meta: Meta<typeof PersonPanel> = {
  title: "Portal/Identities/PersonPanel",
  component: PersonPanel,
  args: {
    person: {
      person_id: PERSON,
      display_name: "Ann Lee",
      job_title: "Designer",
      email: "ann@example.com",
    },
    running: false,
    onDecide: async () => ({
      outcome: { applied: 1, already_decided: 0, items: [] },
      failure: null,
    }),
    onMerged: () => {},
  },
  parameters: { msw: { handlers } },
  beforeEach: () => {
    authStore.setAuthenticated(makeSession());
  },
  decorators: [
    (Story) => (
      <div className="w-[36rem] p-4">
        <Story />
      </div>
    ),
  ],
};
export default meta;

export const Default: StoryObj<typeof PersonPanel> = {};
