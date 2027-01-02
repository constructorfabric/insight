import { setupServer } from "msw/node";
import { afterAll, beforeAll, beforeEach, expect, it } from "vitest";

import { FEEDBACK_MESSAGE_MAX } from "@/api/feedback-client";

import { handlers } from "./handlers";
import { resetIdentityMock } from "./identity-accounts";

const server = setupServer(...handlers);

beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
afterAll(() => server.close());
beforeEach(() => resetIdentityMock());

async function namesFound(path: string): Promise<string[]> {
  const response = await fetch(new URL(`/api/identity/v1/${path}`, window.location.href));
  const body = (await response.json()) as { items: Array<{ display_name: string | null }> };
  return body.items.map((person) => person.display_name ?? "");
}

async function postIdentity(path: string, body: unknown): Promise<{ new_person_id?: string | null }> {
  const response = await fetch(
    new URL(`/api/identity/v1/resolution/${path}`, window.location.href),
    { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }
  );
  return (await response.json()) as { new_person_id?: string | null };
}

it("rejects unsupported metric result entity types", async () => {
  const response = await fetch(
    new URL("/api/analytics/v1/metric-results", window.location.href),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        entity: { type: "other" },
        period: { from: "2026-01-01", to: "2026-01-31" },
        metrics: [],
      }),
    }
  );

  expect(response.status).toBe(400);
});

it("takes a feedback message the service takes: the budget counts characters", async () => {
  const response = await fetch(
    new URL("/api/analytics/v1/feedback", window.location.href),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        message: "🙂".repeat(FEEDBACK_MESSAGE_MAX),
        path: "/portal/overview",
      }),
    }
  );

  expect(response.status).toBe(204);
});

it("refuses a feedback message past the budget", async () => {
  const response = await fetch(
    new URL("/api/analytics/v1/feedback", window.location.href),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        message: "x".repeat(FEEDBACK_MESSAGE_MAX + 1),
        path: "/portal/overview",
      }),
    }
  );

  expect(response.status).toBe(400);
});

it("filters the canonical people mock before paging", async () => {
  const response = await fetch(
    new URL("/api/identity/v1/people?q=carol", window.location.href)
  );
  const body = (await response.json()) as {
    items: Array<{ display_name: string }>;
  };

  expect(body.items.map((person) => person.display_name)).toEqual([
    "Carol Chen",
  ]);
});

it("names each person's manager in the people mock", async () => {
  const response = await fetch(
    new URL("/api/identity/v1/people?q=bob", window.location.href)
  );
  const body = (await response.json()) as {
    items: Array<{ display_name: string; manager_name: string | null }>;
  };

  expect(body.items).toContainEqual(
    expect.objectContaining({ display_name: "Bob Park", manager_name: "Carol Chen" })
  );
});

it.each(["people?q=alice", "persons?q=alice"])(
  "lists the duplicate person of the identity mock in %s",
  async (path) => {
    expect(await namesFound(path)).toEqual(["Alice Kim", "Alice Kim"]);
  }
);

it("lists a person that a decision made, and drops a merged person", async () => {
  const made = await postIdentity("detach", {
    account: { source: "hr", source_id: "01900000-0000-7000-8000-00000000aa03", id: "874" },
    comment: "",
  });
  expect(made.new_person_id).toBeTruthy();
  expect(await namesFound("people?q=ravi%20menon")).toEqual(["Ravi Menon", "Ravi Menon"]);

  await postIdentity("merge", {
    source_person_id: "01900000-0000-7000-8000-0000000000d2",
    target_person_id: "2517cd48-4961-52b3-a401-b0e5a03858a4",
    comment: "",
  });
  expect(await namesFound("persons?q=alice")).toEqual(["Alice Kim"]);
});

it.each([
  ["ravi%20menon", "Operations", "Carol Chen"],
  ["jordan", "Engineering", "Bob Park"],
  ["contractor", "Engineering", "Bob Park"],
])("gives the extra person found by %s a department and a manager", async (q, department, manager) => {
  const response = await fetch(new URL(`/api/identity/v1/people?q=${q}`, window.location.href));
  const body = (await response.json()) as {
    items: Array<{ attributes: { department?: string }; manager_name: string | null }>;
  };

  expect(body.items).toEqual([
    expect.objectContaining({ attributes: expect.objectContaining({ department }), manager_name: manager }),
  ]);
});

it("still serves the session person after a merge takes that person away", async () => {
  const session = "e8a33e91-2658-58dc-8175-ebf473d8be5c";
  await postIdentity("merge", {
    source_person_id: session,
    target_person_id: "2b6c1926-f785-5693-ac00-bdee2729044d",
    comment: "",
  });

  const response = await fetch(new URL(`/api/identity/v1/people/${session}`, window.location.href));

  expect(response.status).toBe(200);
  expect(await response.json()).toMatchObject({ person_id: session, display_name: "Carol Chen" });
  expect(await namesFound("persons?q=carol")).toEqual([]);
});

it("returns canonical person detail from the people mock", async () => {
  const response = await fetch(
    new URL(
      "/api/identity/v1/people/e8a33e91-2658-58dc-8175-ebf473d8be5c",
      window.location.href
    )
  );
  const body = (await response.json()) as {
    person_id: string;
    display_name: string;
  };

  expect(body).toMatchObject({
    person_id: "e8a33e91-2658-58dc-8175-ebf473d8be5c",
    display_name: "Carol Chen",
  });
});
