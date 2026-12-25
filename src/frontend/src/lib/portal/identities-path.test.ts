import { describe, expect, it } from "vitest";

import {
  folderFromPath,
  identitiesSubject,
  repositoryFromPath,
} from "./identities-path";

describe("a named thing in the path", () => {
  it("reads a repository whose name has a slash", () => {
    expect(repositoryFromPath("/explore/dev/repositories/acme/web.api")).toBe("acme/web.api");
  });

  it("reads a folder id", () => {
    expect(folderFromPath("/dashboards/folders/f1")).toBe("f1");
  });

  it.each([
    ["/manage/identities/accounts/github:host:acme/web", { mode: "find", account: "github:host:acme/web" }],
    ["/manage/identities/people/aaaaaaaa-1111-4111-8111-111111111111", { mode: "find", person: "aaaaaaaa-1111-4111-8111-111111111111" }],
    ["/manage/identities/review/github:host:acme/web", { mode: "review", review: "github:host:acme/web" }],
    ["/manage/identities/find", { mode: "find" }],
    ["/manage/identities", { mode: "review" }],
  ] as const)("reads %s", (path, expected) => {
    expect(identitiesSubject(path)).toEqual(expected);
  });
});
