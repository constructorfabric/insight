import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it, vi, beforeEach } from "vitest";

const mocks = vi.hoisted(() => ({
  getAiConfig: vi.fn(),
  getAiCredentialStatus: vi.fn(),
  explainMetric: vi.fn(),
}));

vi.mock("@/api/ai-client", () => mocks);

const admin = vi.hoisted(() => ({ isAdmin: true }));
vi.mock("@/queries/identity-me", () => ({
  useIsAdmin: () => admin,
}));

import { useAiAvailable, useExplainMetric } from "./ai";

function wrapper() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return {
    client,
    Wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  };
}

beforeEach(() => {
  admin.isAdmin = true;
  Object.values(mocks).forEach((fn) => fn.mockReset());
  mocks.getAiConfig.mockResolvedValue({ enabled: true, model: "m" });
  mocks.getAiCredentialStatus.mockResolvedValue({
    configured: true,
    hint: "wxyz",
  });
});

describe("useAiAvailable", () => {
  it("opens on a stand that carries its own key, with nothing stored", async () => {
    mocks.getAiConfig.mockResolvedValue({
      enabled: true,
      model: "m",
      stand_key: true,
    });
    mocks.getAiCredentialStatus.mockResolvedValue({
      configured: false,
      hint: "",
    });
    const { Wrapper } = wrapper();

    const { result } = renderHook(() => useAiAvailable(), { wrapper: Wrapper });

    await waitFor(() => expect(result.current.hasKey).toBe(true));
    expect(mocks.getAiCredentialStatus).not.toHaveBeenCalled();
  });

  it("stays shut for a non-admin where the stand allows only admins to ask", async () => {
    admin.isAdmin = false;
    mocks.getAiConfig.mockResolvedValue({
      enabled: true,
      model: "m",
      stand_key: true,
      admin_only: true,
    });
    const { Wrapper } = wrapper();

    const { result } = renderHook(() => useAiAvailable(), { wrapper: Wrapper });

    await waitFor(() => expect(result.current.featureOn).toBe(true));
    expect(result.current.hasKey).toBe(false);
  });

  it("opens for an admin on the same stand", async () => {
    mocks.getAiConfig.mockResolvedValue({
      enabled: true,
      model: "m",
      stand_key: true,
      admin_only: true,
    });
    const { Wrapper } = wrapper();

    const { result } = renderHook(() => useAiAvailable(), { wrapper: Wrapper });

    await waitFor(() => expect(result.current.hasKey).toBe(true));
  });

  it("is open only when the deployment offers it and a key is stored", async () => {
    const { Wrapper } = wrapper();

    const { result } = renderHook(() => useAiAvailable(), { wrapper: Wrapper });

    await waitFor(() =>
      expect(result.current).toEqual({ featureOn: true, hasKey: true })
    );
  });

  it("never asks about a key on a deployment that does not offer explanations", async () => {
    mocks.getAiConfig.mockResolvedValue({ enabled: false, model: "" });
    const { Wrapper } = wrapper();

    const { result } = renderHook(() => useAiAvailable(), { wrapper: Wrapper });

    await waitFor(() => expect(result.current.featureOn).toBe(false));
    expect(result.current.hasKey).toBe(false);
    expect(mocks.getAiCredentialStatus).not.toHaveBeenCalled();
  });
});

describe("useExplainMetric", () => {
  it("asks for an explanation with the snapshot it was given", async () => {
    mocks.explainMetric.mockResolvedValue({
      text: "…",
      model: "m",
      tenant_context_entries: 0,
      person_context_entries: 1,
    });
    const { Wrapper } = wrapper();
    const snapshot = {
      metric_key: "tasks.closed",
      label: "Tasks closed",
      value: "34",
      period: "month",
      since: "2026-08-01",
      until: "2026-08-22",
      delta: "",
      peer: "",
      help: "",
      trend: [],
    };

    const { result } = renderHook(() => useExplainMetric(), {
      wrapper: Wrapper,
    });
    result.current.mutate(snapshot);

    await waitFor(() =>
      expect(mocks.explainMetric).toHaveBeenCalledWith(snapshot)
    );
  });
});
