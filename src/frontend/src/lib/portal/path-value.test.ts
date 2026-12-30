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

  it("encodes a colon, a percent sign and a space, and leaves a slash as a slash", () => {
    expect(encodePathValue("acme/web:api.v1 100%")).toBe("acme/web%3Aapi.v1%20100%25");
  });
});
