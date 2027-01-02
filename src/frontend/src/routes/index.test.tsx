// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return {
    ...portalRouterMock(),
    redirect: vi.fn((options: unknown) => ({ redirect: options })),
    createFileRoute: () => (options: Record<string, unknown>) => options,
  };
});

import { afterEach, describe, expect, it, vi } from "vitest";

import { setPortalShowPlanned } from "@/lib/portal/portal-store";

import { Route } from "./index";

const viewer = vi.hoisted(() => ({ personId: "aaaaaaaa-1111-4111-8111-111111111111" }));
vi.mock("@/auth", () => ({ getViewerPersonId: () => viewer.personId }));
vi.mock("@/lib/portal/nav-policy", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/portal/nav-policy")>();
  return { ...actual, zoneHidden: (zone: string) => policy.hidden.has(zone) };
});
const policy = vi.hoisted(() => ({ hidden: new Set<string>() }));

afterEach(() => {
  policy.hidden.clear();
  setPortalShowPlanned(false);
});

const route = Route as unknown as {
  beforeLoad: (context: { search: Record<string, unknown> }) => Promise<void>;
  component?: () => React.ReactNode;
};

async function thrownByBeforeLoad(search: Record<string, unknown> = {}): Promise<unknown> {
  try {
    await route.beforeLoad({ search });
  } catch (error) {
    return error;
  }
  return undefined;
}

describe("/", () => {
  it("sends the reader Home", async () => {
    expect(await thrownByBeforeLoad()).toEqual({ redirect: { to: "/home", params: {}, search: {} } });
  });

  it("sends the reader to their own page where the install leaves Home out", async () => {
    policy.hidden.add("overview");

    expect(await thrownByBeforeLoad()).toEqual({
      redirect: { to: "/people/$person", params: { person: viewer.personId }, search: {} },
    });
  });

  it("keeps the shared scope and period through the bounce", async () => {
    const search = { scope: "bbbbbbbb-2222-4222-8222-222222222222", period: "quarter" };

    expect(await thrownByBeforeLoad(search)).toEqual({
      redirect: { to: "/home", params: {}, search },
    });
  });

  it("carries no page of its own to land on", () => {
    expect(route.component).toBeUndefined();
  });
});
