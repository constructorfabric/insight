import { afterEach, describe, expect, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";
import { authStore } from "@/auth/auth-store";
import { makeSession } from "@/test/session";

import { legacyViewer } from "./legacy-viewer";

vi.mock("@/api/identity-client");

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const DEV = "cccccccc-3333-4333-8333-333333333333";

afterEach(() => {
  authStore.reset();
  vi.resetAllMocks();
});

describe("legacyViewer", () => {
  it("does not guess the reader state when the roster read fails", async () => {
    authStore.setAuthenticated(makeSession({ personId: ANN, email: "ann@example.com" }));
    vi.mocked(identityClient.getMe).mockResolvedValue({
      person_id: ANN,
      insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
      roles: [],
      visibility_policy: "org_chart",
    });
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));

    await expect(legacyViewer()).rejects.toThrow("roster");
  });

  it("does not guess the reader state when the viewer read fails", async () => {
    authStore.setAuthenticated(makeSession({ personId: ANN, email: "ann@example.com" }));
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    vi.mocked(identityClient.listPeople).mockResolvedValue({ items: [], next_cursor: null });

    await expect(legacyViewer()).rejects.toThrow("me");
  });

  it("reports no reports when the roster loads and nobody reports to the reader", async () => {
    authStore.setAuthenticated(makeSession({ personId: DEV, email: "dev@example.com" }));
    vi.mocked(identityClient.getMe).mockResolvedValue({
      person_id: DEV,
      insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
      roles: [],
      visibility_policy: "org_chart",
    });
    vi.mocked(identityClient.listPeople).mockResolvedValue({
      items: [
        {
          person_id: DEV,
          display_name: "Dev Report",
          first_name: "Dev",
          last_name: "Report",
          username: "dev.report",
          email: "dev.report@example.com",
          attributes: {},
          manager_person_id: ANN,
          manager_name: "Ann Lead",
        },
      ],
      next_cursor: null,
    });

    await expect(legacyViewer()).resolves.toMatchObject({
      personId: DEV,
      hasReports: false,
    });
  });
});
