// INVARIANT: 41.5rem is the check, person, action and more cells (40 + 224 + 112 + 48 px) plus 240 px of account; change it with them.
export const NARROW_ROW = {
  ticked:
    "grid-cols-[auto_minmax(0,1fr)_auto_auto] [grid-template-areas:'check_account_account_more'_'person_person_action_action'] @min-[41.5rem]:flex",
  plain:
    "grid-cols-[minmax(0,1fr)_auto_auto] [grid-template-areas:'account_account_more'_'person_action_action'] @min-[41.5rem]:flex",
  inline: "grid-cols-[minmax(0,1fr)_auto] [grid-template-areas:'account_more'_'person_person'] @min-[41.5rem]:flex",
} as const;
export const CELL = {
  check: "flex w-10 shrink-0 items-center [grid-area:check] @max-[41.5rem]:border-b-0",
  account: "flex min-w-0 flex-1 items-center [grid-area:account] @max-[41.5rem]:border-b-0",
  person:
    "flex min-w-0 items-center [grid-area:person] @max-[41.5rem]:pt-0 @min-[41.5rem]:w-56 @min-[41.5rem]:flex-none @4xl:w-72",
  action:
    "flex w-24 shrink-0 items-center justify-end px-2 [grid-area:action] @max-[41.5rem]:w-auto @max-[41.5rem]:pt-0",
  // INVARIANT: the person cell with its action inside is as wide as the person and action cells together.
  personWithAction:
    "flex min-w-0 items-center gap-2 [grid-area:person] @max-[41.5rem]:pt-0 @min-[41.5rem]:w-80 @min-[41.5rem]:flex-none @min-[41.5rem]:pe-2 @4xl:w-96",
  more: "flex w-12 shrink-0 items-center justify-end px-2 [grid-area:more] @max-[41.5rem]:border-b-0",
} as const;
