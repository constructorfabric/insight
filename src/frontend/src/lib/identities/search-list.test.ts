import { describe, expect, it } from "vitest";

import { searchListState } from "./search-list";

const SETTLED = {
  data: { pages: [] },
  isFetching: false,
  isFetchingNextPage: false,
  isPlaceholderData: false,
  hasNextPage: false,
};
const ANSWERED = { query: "ann", debounced: "ann", asked: true, shown: 0 };

describe("searchListState", () => {
  it.each([
    [
      "an answered, exhausted, empty list claims no matches",
      SETTLED,
      ANSWERED,
      true,
    ],
    [
      "a page whose rows were all excluded claims nothing while another is unread",
      { ...SETTLED, hasNextPage: true },
      ANSWERED,
      false,
    ],
    [
      "a list with rows to show claims nothing",
      SETTLED,
      { ...ANSWERED, shown: 2 },
      false,
    ],
    [
      "placeholder rows from the previous term claim nothing",
      { ...SETTLED, isPlaceholderData: true },
      ANSWERED,
      false,
    ],
    [
      "a field typed ahead of the debounce claims nothing",
      SETTLED,
      { ...ANSWERED, query: "anna" },
      false,
    ],
    [
      "a first page still on its way claims nothing",
      { ...SETTLED, isFetching: true },
      ANSWERED,
      false,
    ],
    [
      "a list nobody asked claims nothing",
      SETTLED,
      { ...ANSWERED, asked: false },
      false,
    ],
    [
      "a list with no answer yet claims nothing",
      { ...SETTLED, data: undefined },
      ANSWERED,
      false,
    ],
  ])("%s", (_case, list, terms, expected) => {
    expect(searchListState(list, terms).noMatches, `case: ${_case}`).toBe(
      expected
    );
  });

  it.each([
    [
      "placeholder rows answer the previous term",
      { ...SETTLED, isPlaceholderData: true },
      ANSWERED,
      true,
    ],
    [
      "rows answer the previous term while the field is ahead of the debounce",
      SETTLED,
      { ...ANSWERED, query: "anna" },
      true,
    ],
    ["rows fetched for the field answer it", SETTLED, ANSWERED, false],
    [
      "placeholder rows of a cleared field answer nothing, since nothing is asked",
      { ...SETTLED, isPlaceholderData: true },
      { query: "", debounced: "", asked: false, shown: 0 },
      false,
    ],
  ])("%s", (_case, list, terms, expected) => {
    expect(
      searchListState(list, terms).answersPreviousTerm,
      `case: ${_case}`
    ).toBe(expected);
  });

  it.each([
    [
      "fetching a first page is loading",
      { ...SETTLED, isFetching: true },
      true,
    ],
    [
      "fetching a next page is not loading",
      { ...SETTLED, isFetching: true, isFetchingNextPage: true },
      false,
    ],
  ])("%s", (_case, list, expected) => {
    expect(searchListState(list, ANSWERED).loading, `case: ${_case}`).toBe(
      expected
    );
  });

  it.each([
    [
      "an asked list with another page has one to read",
      { ...SETTLED, hasNextPage: true },
      true,
      true,
    ],
    [
      "an unasked list has no page to read",
      { ...SETTLED, hasNextPage: true },
      false,
      false,
    ],
    ["the last page leaves none to read", SETTLED, true, false],
    [
      "placeholder rows of the previous term leave no page of this term to read",
      { ...SETTLED, hasNextPage: true, isPlaceholderData: true },
      true,
      false,
    ],
  ])("%s", (_case, list, asked, expected) => {
    expect(
      searchListState(list, { ...ANSWERED, asked }).unreadPage,
      `case: ${_case}`
    ).toBe(expected);
  });
});
