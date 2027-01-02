import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth: vi.fn() }));

import { fetchWithAuth } from "@/api/fetch-with-auth";

import { getConnectorHealth, getConnectorSyncs, requestConnectorSync } from "./connector-health-client";
import { ConnectorsApiError } from "./connectors-client";

const mockFetch = fetchWithAuth as unknown as ReturnType<typeof vi.fn>;

function response(
  body: unknown,
  init?: { ok?: boolean; status?: number },
): Response {
  return {
    ok: init?.ok ?? true,
    status: init?.status ?? 200,
    json: async () => body,
  } as unknown as Response;
}

beforeEach(() => {
  mockFetch.mockReset();
});

describe("getConnectorHealth", () => {
  it("reads the instance-wide summary", async () => {
    const summary = {
      as_of: "2026-01-15T09:12:00.000Z",
      checked_at: "2026-01-15T09:06:00.000Z",
      typical_read_interval_ms: 900_000,
      history_available: true,
      connectors: [],
    };
    mockFetch.mockResolvedValueOnce(response(summary));

    await expect(getConnectorHealth()).resolves.toEqual(summary);
    expect(mockFetch).toHaveBeenCalledWith("/api/connectors/v1/connector-health");
  });

  it("surfaces a refusal as an API error rather than an empty page", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ title: "forbidden" }, { ok: false, status: 403 }),
    );

    await expect(getConnectorHealth()).rejects.toBeInstanceOf(ConnectorsApiError);
  });
});

describe("getConnectorSyncs", () => {
  it("reads one connector's window", async () => {
    const history = { connector: "example-tracker", syncs: [], window: 50 };
    mockFetch.mockResolvedValueOnce(response(history));

    await expect(getConnectorSyncs({ connector: "example-tracker" })).resolves.toEqual(history);
    expect(mockFetch).toHaveBeenCalledWith(
      "/api/connectors/v1/connector-health/example-tracker/syncs",
    );
  });

  it("encodes the connector, so a name never becomes part of the path", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ connector: "x", syncs: [], window: 50 }),
    );

    await getConnectorSyncs({ connector: "a/b?c" });

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/connectors/v1/connector-health/a%2Fb%3Fc/syncs",
    );
  });

  it("narrows the window to one installation by its source alone", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ connector: "claude-team", syncs: [], window: 50 }),
    );

    await getConnectorSyncs({
      connector: "claude-team",
      tenant_id: "acme",
      source_id: "claude-team-second",
    });

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/connectors/v1/connector-health/claude-team/syncs" +
        "?source_id=claude-team-second",
    );
  });

  it("surfaces a failure rather than an empty window", async () => {
    mockFetch.mockResolvedValueOnce(
      response(null, { ok: false, status: 500 }),
    );

    await expect(getConnectorSyncs({ connector: "example-tracker" })).rejects.toBeInstanceOf(
      ConnectorsApiError,
    );
  });
});


describe("requestConnectorSync", () => {
  const instance = { connector: "example-tracker", source_id: "main" };
  const path = "/api/connectors/v1/connectors/example-tracker/main/syncs";

  it("posts a start request for the chosen connection with an idempotency key", async () => {
    mockFetch.mockResolvedValueOnce(response({ sync_id: "started-run" }, { status: 202 }));

    await expect(
      requestConnectorSync(instance, { kind: "start", requestId: "example-request" })
    ).resolves.toEqual({ sync_id: "started-run" });
    expect(mockFetch).toHaveBeenCalledWith(path, {
      method: "POST",
      headers: { "Idempotency-Key": "example-request" },
    });
  });

  it("cancels the selected run with the execution timestamp from the row", async () => {
    const started = "2026-01-15T12:00:00Z";
    mockFetch.mockResolvedValueOnce(response({ sync_id: "run/older" }, { status: 202 }));

    await expect(
      requestConnectorSync(instance, {
        kind: "cancel",
        runId: "run/older",
        executionStartedAt: started,
      })
    ).resolves.toEqual({ sync_id: "run/older" });
    expect(mockFetch).toHaveBeenCalledWith(path + "/run%2Folder/cancel", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ execution_started_at: started }),
    });
  });

  it("keeps the problem returned for a sync conflict", async () => {
    const problem = { detail: "The connector is paused." };
    mockFetch.mockResolvedValueOnce(response(problem, { ok: false, status: 409 }));

    await expect(
      requestConnectorSync(instance, { kind: "start", requestId: "example-request" })
    ).rejects.toMatchObject({ status: 409, body: problem });
  });
});
