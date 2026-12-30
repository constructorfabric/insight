import { describe, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";

import { ANN } from "./fixtures";
import { installPortalPages, renderAt, signedInAs, waitForPath } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

describe("the root path", () => {
  it("opens Home from the root path while the roster is pending", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockReturnValue(new Promise(() => {}));
    const { router } = renderAt("/");

    await waitForPath(router, "/home");
  });
});
