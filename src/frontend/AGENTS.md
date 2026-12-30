# Frontend agent notes

React 19 SPA (Vite, TanStack Router + Query, Tailwind 4 + `@gears-frontx/ui-kit`, MSW for mocks).
Run every command from this directory — `pnpm` is scoped here, not to the repository root.

## Commands

| Task | Command |
|---|---|
| Dev server | `pnpm dev` |
| Lint | `pnpm lint` |
| Typecheck | `pnpm typecheck` |
| Unit tests | `pnpm test` |
| Full CI suite (unit + story, merged coverage) | `pnpm test:coverage:ci` |

## What CI enforces

`ci.yml`'s `js` job runs lint, typecheck and `test:coverage:ci`, then hands one Cobertura report to
the repository-wide `coverage-gate`. Both vitest projects run in that single pass, so a component
covered only by a story still counts.

New and changed lines must reach 80% coverage, and so must the component overall (`OVERALL_MIN` in
`scripts/ci/coverage.py`). Paths excluded from
`vitest.config.ts`'s coverage config are invisible to both gates rather than scored zero, so adding
a file there silently removes it from enforcement.

The story suite runs in a browser, so CI executes this job inside the Playwright image; the image
tag must track the `playwright` version in `package.json`.

## Conventions

- Route files under `src/routes/` stay thin — they wrap a screen component and nothing else.
- API access goes through the clients in `src/api/` and the hooks in `src/queries/`; components do
  not call `fetch` directly. Copy the approach of `src/api/api-tokens-client.ts` and
  `src/queries/api-tokens.ts`.
- Metric semantics are server-owned. Do not invent user-facing metric names, descriptions or units
  here — take them from the API response.
- A component test in jsdom replaces the client or the query hook with `vi.mock`. Copy
  `src/components/portal/api-tokens-view.test.tsx`. A component test in a browser is a story with
  `tags: ["test"]`. Read `docs/testing/storybook-component-tests.md`.

## Before you build a control

The UI kit and the app already contain most of the controls that a page needs. Before you write one:

1. Find the job in the table below. If it is there, open the reference file, copy its approach and stop.
2. If it is not there, search `src/components/`, `src/hooks/` and `src/lib/` for the job and for the name
   of the kit component.
3. If the app has no component, read the "Components" section of
   `node_modules/@gears-frontx/ui-kit/llms.txt`. Then read
   `node_modules/@gears-frontx/ui-kit/dist/docs/<component>.md`. Both files exist after `pnpm install`.

If a composed component does the job, use it. Do not assemble its parts again. For example, use
`DatePicker` for a plain date.

Build a new control or helper only when no existing one does the job. Build a control from kit
primitives.

| Job | Use | Reference file |
|---|---|---|
| Form in a dialog, with field errors | Kit `Dialog`, `FieldGroup`, `Field`, `FieldLabel`, `FieldError` | `src/components/portal/connector-instances/`: `index.tsx` for the `Dialog`, `connector-form.tsx` for the form, `connector-field.tsx` for each field type |
| Error text | Kit `FieldError` for a field; kit `Alert` with `variant="destructive"` for a form, a dialog or a page section | `FieldError` and `Refusal` in `src/components/portal/connector-instances/connector-form.tsx` |
| One date | Kit `DatePicker`, with `pickerDate` and `pickedDay` from `src/lib/picker-day.ts` | The `DatePicker` element in `src/components/alerts/moment-input.tsx` |
| One date in a form with field errors | Kit `Input` with a `Calendar` in a `Popover`, because `DatePicker` does not accept `aria-invalid` or `aria-describedby` | `DateInput` in `src/components/portal/connector-instances/connector-field.tsx`; add `fixedWeeks` to the `Calendar` |
| Date range of a page | App `PeriodSelectorBar`; on a dashboard, app `RangePicker` | `src/components/widgets/period-selector-bar.tsx`, `src/components/custom/range-picker.tsx` |
| One choice from a short list | Kit `Select`, or app `FieldSelect` for options with a value and a label | `src/components/alerts/field-select.tsx` |
| One choice from a list with search | Kit `Combobox` | `node_modules/@gears-frontx/ui-kit/dist/docs/combobox.md`; for a list from the server, `src/components/custom/definition-picker.tsx`, but with kit `Button` for Retry |
| One person | App `PersonPicker`; on the identities pages, app `PersonCombobox` | `src/components/portal/person-picker.tsx`, `src/components/portal/identities/person-combobox.tsx` |
| Several typed values | Kit `Combobox` with `ComboboxChips` | `ListInput` in `src/components/portal/connector-instances/connector-field.tsx` |
| Table | Kit `Table` | `src/components/portal/api-tokens-view.tsx` |
| Pages of a list | Kit `Pagination` with `PaginationPreviousButton` and `PaginationNextButton` | `node_modules/@gears-frontx/ui-kit/dist/docs/pagination.md` |
| More rows on scroll | App hook `useAutoLoadOnScroll` | `src/components/custom/definition-paging.tsx` |
| Menu of a row or a card | Kit `DropdownMenu`. The trigger is a ghost `Button` with the `Ellipsis` icon and an `aria-label` | `src/components/portal/connector-instances/row-menu.tsx` |
| Tooltip | Kit `Tooltip`. The app root already has the `TooltipProvider` | `LabelsToggle` in `src/components/portal/lens-rail.tsx` |
| Confirmation of an action | App `ConfirmDialog`, with `destructive` for a deletion; on the identities pages, app `DecisionConfirm` | `src/components/portal/connector-instances/index.tsx`, `src/components/portal/identities/decision-confirm.tsx` |
| Loading, error and empty states | App `CenteredSpinner`; app `ComingSoon` with `state="error"` and `onRetry`; kit `Empty` | `src/components/custom/definition-list.tsx` |
| Short notice after an action | Kit `toast.add` | `src/components/feedback-dialog.tsx` |
| Number, metric value or date as text | The formatters in `src/lib/format.ts` | `src/components/portal/api-tokens-view.tsx` |
| Copy button, debounced value, file download | `CopyValueButton`, `useDebouncedValue`, `downloadBlob` | `src/components/copy-value-button.tsx`, `src/hooks/use-debounced-value.ts`, `src/lib/download.ts` |

Obey these rules in each control:

- Do not change the colors, the borders or the text style of a kit component. Select its look with its
  props, such as `variant` and `size`. Use `className` for width, position and spacing.
- If you put a `Calendar` in a popover, give it the `fixedWeeks` prop. Without this prop, the popover
  height changes with the month. `DatePicker` does not have this prop. Do not replace `DatePicker` for
  this reason.
- Take icons from `lucide-react`. Pass the icon of a `Button` in the `icon` prop, not as a child.
- Take text sizes from the roles in `src/lib/type-scale.ts`. Take colors from the kit tokens.
  `pnpm lint` rejects classes such as `text-[13px]` and `text-red-500`. Lint does not find all of them.
- Put user-facing text in `src/locales/en/translation.json`. Read it with `useTranslation`. If the file
  that you change has its English text in the code, follow that file.

In your report, list each control that you added or changed. For each one, give the component that you
used and the file that you copied. For each new control or helper, give the searches that you did. Name
the nearest existing component and the prop or behavior that it does not have.
