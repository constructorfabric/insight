import { describe, expect, it } from "vitest";

import { decodePathValue, encodePathValue } from "./path-value";

describe("a path value from data", () => {
  it.each([
    "acme/web.api",
    "src:acme/api",
    "name with space",
    "100%",
    "a.b",
    "github:host:acme%2Fweb",
  ])("round-trips %s and keeps a slash out of percent-encoding", (value) => {
    const encoded = encodePathValue(value);
    expect(encoded.toLowerCase()).not.toContain("%2f");
    expect(encoded.toLowerCase()).not.toContain("%2e");
    expect(decodePathValue(encoded)).toBe(value);
  });
});
