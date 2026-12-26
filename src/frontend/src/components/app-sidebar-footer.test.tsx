// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement, ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";

let currentPath = "/";

vi.mock("@tanstack/react-router", async () => {
  const { matchesFor } = await import("@/test/portal-router");
  return {
    Link: ({
      to,
      params,
      search: _search,
      children,
      ...rest
    }: {
      to: string;
      params?: Record<string, string>;
      search?: unknown;
      children?: React.ReactNode;
    } & Record<string, unknown>) => (
      <a
        data-testid="link"
        data-to={to.replace(/\$(\w+)/g, (_, key: string) => params?.[key] ?? "")}
        {...rest}
      >
        {children}
      </a>
    ),
    useRouterState: ({ select }: { select: (state: unknown) => unknown }) =>
      select({ location: { pathname: currentPath } }),
    useRouter: () => ({
      getMatchedRoutes: (path: string) => {
        const match = matchesFor(path)[0];
        return [match ? [{ options: { staticData: match.staticData } }] : [], match?.params ?? {}, undefined];
      },
    }),
  };
});

vi.mock("@/auth", () => ({
  useViewer: () => ({ email: "alice@x.io", personId: null }),
}));

vi.mock("@/queries/ic-dashboard", () => ({
  useIcPerson: () => ({ data: undefined }),
}));

vi.mock("@/components/sidebar-settings", () => ({
  SidebarSettings: () => null,
}));

vi.mock("@/components/theme-switcher", () => ({
  ThemeSwitcher: () => null,
}));

const mocks = vi.hoisted(() => ({ openFeedback: vi.fn(), isAdmin: false }));

vi.mock("@/queries/identity-me", () => ({
  useIsAdmin: () => ({ isAdmin: mocks.isAdmin }),
}));

vi.mock("@/components/feedback-context", () => ({
  useFeedbackDialog: () => ({ openFeedback: mocks.openFeedback }),
}));

vi.mock("@gears-frontx/ui-kit", () => ({
  Avatar: ({ children }: { children?: React.ReactNode }) => (
    <span>{children}</span>
  ),
  AvatarFallback: ({ children }: { children?: React.ReactNode }) => (
    <span>{children}</span>
  ),
}));

vi.mock("@gears-frontx/ui-kit", async (importOriginal) => {
  const { cloneElement, isValidElement } = await import("react");
  const passthrough = ({ children }: { children?: React.ReactNode }) => (
    <div>{children}</div>
  );
  return {
    ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
    SidebarMenu: passthrough,
    SidebarMenuItem: passthrough,
    // INVARIANT: the kit's button merges into `render`; the label lands inside the anchor.
    SidebarMenuButton: ({
      children,
      isActive,
      onClick,
      render: renderProp,
    }: {
      children?: React.ReactNode;
      isActive?: boolean;
      onClick?: () => void;
      render?: React.ReactNode;
    }) => (
      <div
        data-testid="menu-button"
        data-active={String(Boolean(isActive))}
        onClick={onClick}
      >
        {isValidElement(renderProp)
          ? cloneElement(renderProp, {}, children)
          : children}
      </div>
    ),
  };
});

import { AppSidebarFooter } from "./app-sidebar-footer";

function entry(label: string): HTMLElement {
  return screen
    .getByText(label)
    .closest('[data-testid="menu-button"]') as HTMLElement;
}

function linkOf(label: string): HTMLElement {
  return entry(label).querySelector('[data-testid="link"]') as HTMLElement;
}

const fetchMock = () => globalThis.fetch as ReturnType<typeof vi.fn>;

function renderFooter(ui: ReactElement): QueryClient {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(ui, {
    wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  });
  return client;
}

function releaseFile(status: number, body: string, contentType: string) {
  fetchMock().mockImplementation(
    async () =>
      new Response(body, { status, headers: { "Content-Type": contentType } }),
  );
}

beforeEach(() => {
  currentPath = "/";
  mocks.openFeedback.mockClear();
  mocks.isAdmin = false;
  vi.stubGlobal("fetch", vi.fn());
  releaseFile(404, "<html>404 Not Found</html>", "text/html");
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("AppSidebarFooter", () => {
  it("names the portal's Manage surfaces", () => {
    renderFooter(<AppSidebarFooter />);

    expect(linkOf("What's new")).toHaveAttribute("data-to", "/manage/news");
  });

  it("offers an admin the API tokens page", () => {
    mocks.isAdmin = true;
    renderFooter(<AppSidebarFooter />);

    expect(linkOf("API tokens")).toHaveAttribute(
      "data-to",
      "/manage/api-tokens",
    );
  });

  it("hides API tokens from a viewer who is not an admin", () => {
    renderFooter(<AppSidebarFooter />);

    expect(screen.queryByText("API tokens")).toBeNull();
  });

  it("marks the Manage surface the portal is showing", () => {
    currentPath = "/manage/news";
    renderFooter(<AppSidebarFooter />);

    expect(entry("What's new")).toHaveAttribute("data-active", "true");
  });

  it("marks nothing when Manage shows another surface", () => {
    currentPath = "/manage/usage";
    renderFooter(<AppSidebarFooter />);

    expect(entry("What's new")).toHaveAttribute("data-active", "false");
  });

  it("marks nothing from a zone the portal is not showing", () => {
    currentPath = "/people/019e2800-0000-7000-8000-00000000a11c";
    renderFooter(<AppSidebarFooter />);

    expect(entry("What's new")).toHaveAttribute("data-active", "false");
  });

  it("reports a navigation", async () => {
    const user = userEvent.setup();
    const onNavigate = vi.fn();
    renderFooter(<AppSidebarFooter onNavigate={onNavigate} />);

    await user.click(screen.getByText("What's new"));
    expect(onNavigate).toHaveBeenCalledTimes(1);
  });

  it("asks the shell for the feedback dialog and dismisses the menu it sits in", async () => {
    const onNavigate = vi.fn();
    renderFooter(<AppSidebarFooter onNavigate={onNavigate} />);

    await userEvent.click(entry("Feedback"));

    expect(mocks.openFeedback).toHaveBeenCalled();
    expect(onNavigate).toHaveBeenCalled();
  });

  it("offers feedback without navigating anywhere", () => {
    renderFooter(<AppSidebarFooter />);

    expect(entry("Feedback").querySelector('[data-testid="link"]')).toBeNull();
  });

  it("leaves feedback out where the shell already offers it", () => {
    renderFooter(<AppSidebarFooter showFeedback={false} />);

    expect(screen.queryByText("Feedback")).toBeNull();
  });

  it("shows the installed version and its build", async () => {
    releaseFile(
      200,
      JSON.stringify({ version: "1.2.3", build: "2026.01.01.00.00-abc1234" }),
      "application/json",
    );

    renderFooter(<AppSidebarFooter />);

    expect(await screen.findByText("1.2.3")).toBeInTheDocument();
    expect(screen.getByText("2026.01.01.00.00-abc1234")).toBeInTheDocument();
  });

  it("shows no release when the install publishes none", async () => {
    const client = renderFooter(<AppSidebarFooter />);

    await waitFor(() => expect(fetchMock()).toHaveBeenCalled());
    await waitFor(() => expect(client.isFetching()).toBe(0));

    expect(screen.queryByText(/^\d+\.\d+\.\d+/)).toBeNull();
  });
});
