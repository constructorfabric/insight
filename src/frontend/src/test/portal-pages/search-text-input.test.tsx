import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";

import { ANN, ANN_ROSTER } from "./fixtures";
import { installPortalPages, loadedPage, renderAt, signedInAs } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

const TEXT_BOXES = [
  { page: "Roster", path: `/people/${ANN}/team/roster`, key: "q" },
  { page: "the dashboards list", path: "/dashboards", key: "q" },
  { page: "the metrics list", path: "/dashboards/metrics", key: "q" },
  { page: "the alerts list", path: "/dashboards/alerts", key: "q" },
  { page: "Platform usage", path: "/manage/usage", key: "q" },
  { page: "the identity find page", path: "/manage/identities/find", key: "find" },
];

describe("text that the reader types in a search box", () => {
  it.each(TEXT_BOXES)("keeps the caret in the middle of the text on $page", async ({ path, key }) => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt(`${path}?${key}=review`);

    const box = await screen.findByDisplayValue<HTMLInputElement>("review");
    await userEvent.type(box, "xyz", { initialSelectionStart: 2, initialSelectionEnd: 2 });

    expect(box).toHaveValue("rexyzview");
    expect(box.selectionStart).toBe(5);
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ [key]: "rexyzview" });
    });
  });

  it("reads the reader and the roster no more times for each letter on Roster", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/roster`);
    await loadedPage("page-people-employees");
    const readsBefore = [
      vi.mocked(identityClient.getMe).mock.calls.length,
      vi.mocked(identityClient.listPeople).mock.calls.length,
    ];

    await userEvent.type(screen.getByPlaceholderText(/Search name/), "Dev");
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ q: "Dev" });
    });
    expect([
      vi.mocked(identityClient.getMe).mock.calls.length,
      vi.mocked(identityClient.listPeople).mock.calls.length,
    ]).toStrictEqual(readsBefore);
  });

  it("shows each letter at once while the server is slow", async () => {
    signedInAs(ANN);
    renderAt(`/people/${ANN}/team/roster`);
    await loadedPage("page-people-employees");
    vi.mocked(identityClient.listPeople).mockImplementation(
      () =>
        new Promise((resolve) => {
          setTimeout(() => resolve({ items: ANN_ROSTER, next_cursor: null }), 300);
        }),
    );

    const box = screen.getByPlaceholderText(/Search name/);
    await userEvent.type(box, "Dev Report");
    expect(box).toHaveValue("Dev Report");
  });
});
