import { describe, expect, it } from "vitest";

import i18n from "@/i18n";

import {
  personDisplayName,
  personName,
  personNames,
  type PersonNaming,
} from "./person-display";

const t = i18n.t.bind(i18n);

describe("person naming precedence", () => {
  it.each<[string, PersonNaming, string]>([
    [
      "display name wins over every other field",
      { display_name: "Ann Smith", username: "asmith", email: "a@example.com" },
      "Ann Smith",
    ],
    [
      "an empty display name falls back to the username",
      { display_name: "", username: "asmith", email: "a@example.com" },
      "asmith",
    ],
    [
      "a whitespace-only display name is not a name",
      { display_name: "   ", username: "asmith" },
      "asmith",
    ],
    [
      "the e-mail comes only after the username",
      { display_name: "", username: "", email: "1+a@noreply.example.com" },
      "1+a@noreply.example.com",
    ],
    [
      "absent fields read the same as empty ones",
      { username: "asmith" },
      "asmith",
    ],
    [
      "null fields read the same as empty ones",
      { display_name: null, username: null, email: "a@example.com" },
      "a@example.com",
    ],
  ])("%s", (_rule, fields, expected) => {
    expect(personName(fields)).toBe(expected);
  });

  it("knows no name when every field is blank", () => {
    expect(personName({ display_name: "", username: " ", email: "" })).toBeNull();
  });

  it("falls back to the person id only after every named field", () => {
    const anonymous = { person_id: "p-anon", display_name: "", username: "" };
    expect(personDisplayName(anonymous)).toBe("p-anon");
  });
});

describe("a list of person names", () => {
  const BOB = { person_id: "p-bob", display_name: "Bob Park" };
  const CAROL = { person_id: "p-carol", display_name: "Carol Chen" };
  const NAMELESS = { person_id: "p-nameless", display_name: "" };

  it.each<[string, Parameters<typeof personNames>[0], string]>([
    ["names one person", [BOB], "Bob Park"],
    ["joins two names", [BOB, CAROL], "Bob Park and Carol Chen"],
    ["names one person with no name as unnamed", [NAMELESS], "an unnamed person"],
    ["counts the people with no name once", [NAMELESS, BOB, NAMELESS], "Bob Park and 2 unnamed people"],
  ])("%s", (_rule, people, expected) => {
    expect(personNames(people, t)).toBe(expected);
  });
});
