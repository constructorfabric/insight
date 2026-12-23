import { describe, expect, it, vi, beforeEach } from "vitest";

const mocks = vi.hoisted(() => ({
  fetchWithAuth: vi.fn(),
}));

vi.mock("@/api/fetch-with-auth", () => ({
  fetchWithAuth: mocks.fetchWithAuth,
}));

import {
  explainMetric,
  getAiConfig,
  getAiCredentialStatus,
  type MetricSnapshot,
} from "./ai-client";
import { AnalyticsApiError } from "@/api/analytics-client";

const BASE = "/api/analytics/v1";

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function lastCall(): [string, RequestInit] {
  const call = mocks.fetchWithAuth.mock.calls.at(-1);
  return [String(call?.[0]), (call?.[1] ?? {}) as RequestInit];
}

const SNAPSHOT: MetricSnapshot = {
  metric_key: "tasks.closed",
  label: "Tasks closed",
  value: "34",
  period: "month",
  since: "2026-08-01",
  until: "2026-08-22",
  delta: "+6 since last month",
  peer: "Team median 27",
  help: "",
  trend: [1, null, 3],
};

beforeEach(() => {
  mocks.fetchWithAuth.mockReset();
});

describe("ai-client", () => {
  it("reads whether the deployment offers explanations", async () => {
    mocks.fetchWithAuth.mockImplementation(() =>
      jsonResponse({ enabled: true, model: "claude-sonnet-5" })
    );

    await expect(getAiConfig()).resolves.toEqual({
      enabled: true,
      model: "claude-sonnet-5",
    });
    expect(lastCall()[0]).toBe(`${BASE}/ai/config`);
  });

  it("reads the stored-key state without ever receiving a key", async () => {
    mocks.fetchWithAuth.mockImplementation(() =>
      jsonResponse({ configured: true, hint: "wxyz" })
    );

    const status = await getAiCredentialStatus();

    expect(status).toEqual({ configured: true, hint: "wxyz" });
    expect(Object.keys(status)).not.toContain("token");
  });

  it("asks for an explanation with the tile as the body", async () => {
    mocks.fetchWithAuth.mockImplementation(() =>
      jsonResponse({
        text: "…",
        model: "claude-sonnet-5",
        tenant_context_entries: 1,
        person_context_entries: 2,
      })
    );

    const answer = await explainMetric(SNAPSHOT);

    expect(answer.model).toBe("claude-sonnet-5");
    expect(lastCall()[1].body).toBe(JSON.stringify(SNAPSHOT));
  });

  it("raises the API error a refused call carries", async () => {
    mocks.fetchWithAuth.mockImplementation(() =>
      jsonResponse({ detail: "no key" }, 400)
    );

    await expect(explainMetric(SNAPSHOT)).rejects.toBeInstanceOf(
      AnalyticsApiError
    );
  });

  it("raises rather than returning a half-read body", async () => {
    mocks.fetchWithAuth.mockImplementation(
      () => new Response("not json", { status: 200 })
    );

    await expect(getAiConfig()).rejects.toBeInstanceOf(AnalyticsApiError);
  });
});
