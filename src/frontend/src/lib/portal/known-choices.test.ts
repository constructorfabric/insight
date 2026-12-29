import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";

import { knownChoicesFromCache } from "./known-choices";

const ENGINEER = "00000000-0000-4000-8000-0000000000a1";

describe("knownChoicesFromCache", () => {
  it("reads scoring roles and metric keys from a warm cache", () => {
    const client = new QueryClient();
    client.setQueryData(["scoring", "list", ""], {
      roles: [{ id: ENGINEER, name: "Engineer" }],
    });
    client.setQueryData(["metric-definitions"], {
      metrics: [{ metric_key: "git.commits" }],
    });
    client.setQueryData(["personal-metrics"], [{ id: "Focus_Hours-2" }]);

    const known = knownChoicesFromCache(client);
    expect(known.roles?.has(ENGINEER)).toBe(true);
    expect(known.metrics?.has("git.commits")).toBe(true);
    expect(known.metrics?.has("personal.Focus_Hours-2")).toBe(true);
  });

  it("knows the Lines column when the catalogue has both of its metrics", () => {
    const client = new QueryClient();
    client.setQueryData(["personal-metrics"], []);
    client.setQueryData(["metric-definitions"], {
      metrics: [
        { metric_key: "git.default_branch_lines_added" },
        { metric_key: "git.default_branch_lines_removed" },
      ],
    });

    expect(knownChoicesFromCache(client).metrics?.has("git.default_branch_lines")).toBe(true);
  });

  it("leaves roles and metrics unknown when the cache is cold", () => {
    expect(knownChoicesFromCache(new QueryClient())).toEqual({});
  });

  it("does not treat a partial metric catalogue as known", () => {
    const client = new QueryClient();
    client.setQueryData(["metric-definitions"], {
      metrics: [{ metric_key: "git.commits" }],
    });
    expect(knownChoicesFromCache(client).metrics).toBeUndefined();
  });
});
