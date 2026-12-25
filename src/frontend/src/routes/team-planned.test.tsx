// @vitest-environment jsdom
vi.hoisted(() => {
  window.__INSIGHT_CONFIG__ = { nav: { planned: ["zone:people/item:roster"] } };
});

vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock, portalRouter, matchesFor } = await import("@/test/portal-router");
  return {
    ...portalRouterMock(),
    redirect: (options: unknown) => ({ redirect: options }),
    createFileRoute: () => (options: Record<string, unknown>) => ({
      ...options,
      useParams: () => matchesFor(portalRouter.pathname)[0]?.params ?? {},
    }),
  };
});
vi.mock("@/components/portal/people-view", () => ({
  PeopleView: (props: object) => <output>{JSON.stringify(props)}</output>,
}));
vi.mock("@/components/portal/team-page", () => ({
  TeamPage: (props: object) => <output>{JSON.stringify(props)}</output>,
}));

import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setPortalShowPlanned } from "@/lib/portal/portal-store";
import { portalRouter } from "@/test/portal-router";

import { Route as TeamIndex } from "./_shell.people.$person.team.index";

const PERSON = "aaaaaaaa-1111-4111-8111-111111111111";

const openTeamPage = () => {
  act(() => portalRouter.reset(`/people/${PERSON}/team`));
  const Page = (TeamIndex as unknown as { component: () => React.ReactNode }).component;
  render(<Page />);
  return JSON.parse(screen.getByRole("status").textContent ?? "null");
};

afterEach(() => {
  act(() => setPortalShowPlanned(false));
});

describe("the team page on an install that plans My team", () => {
  it("opens Roster · by role while planned sections are off", () => {
    expect(openTeamPage()).toEqual({ person: PERSON, item: "employees" });
  });

  it("opens My team while planned sections are on", () => {
    act(() => setPortalShowPlanned(true));

    expect(openTeamPage()).toEqual({ person: PERSON, item: "roster" });
  });
});
