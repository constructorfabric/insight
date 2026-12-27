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

## Before you build a control

The UI kit and the app already contain most of the controls that a page needs. Before you write one:

1. Find the job in the table below. Open the reference file and copy its approach.
2. If the table does not have the job, read `node_modules/@gears-frontx/ui-kit/llms.txt`. It lists
   each kit component and its purpose. The document of one component is
   `node_modules/@gears-frontx/ui-kit/dist/docs/<component>.md`. Both exist after `pnpm install`.
3. Search `src/components/`, `src/hooks/` and `src/lib/` for a component or a helper of the app.

If a composed component exists, use it. Do not assemble its parts again. For example, `DatePicker`
already contains the input, the popover and the calendar.

Build a control from kit primitives, or add a helper beside an existing one, only when no existing one
does the job. Give the reason in the pull request description.

| Job | Use | Reference file |
|---|---|---|
| Form in a dialog, with field errors | Kit `Dialog`, `FieldGroup`, `Field`, `FieldLabel`, `FieldError` | `src/components/portal/connector-instances/connector-form.tsx` |
| One date | Kit `DatePicker`, with `pickerDate` and `pickedDay` from `src/lib/picker-day.ts` | `src/components/alerts/moment-input.tsx` |
| Date range of a page | App `PeriodSelectorBar`; on a dashboard, app `RangePicker` | `src/components/widgets/period-selector-bar.tsx`, `src/components/custom/range-picker.tsx` |
| One choice from a short list | Kit `Select`, or app `FieldSelect` for options with a value and a label | `src/components/alerts/field-select.tsx` |
| One choice from a list with search | Kit `Combobox` | `src/components/custom/definition-picker.tsx` |
| One person | App `PersonPicker`; on the identities pages, app `PersonCombobox` | `src/components/portal/person-picker.tsx`, `src/components/portal/identities/person-combobox.tsx` |
| Several typed values | Kit `Combobox` with `ComboboxChips` | `src/components/alerts/value-list.tsx` |
| Search box | Kit `Input` with `type="search"` and `icon={<Search />}` | `src/components/custom/definition-search.tsx` |
| Table | Kit `Table` | `src/components/portal/api-tokens-view.tsx` |
| Menu of a row or a card | Kit `DropdownMenu`. The trigger is a ghost `Button` with the `Ellipsis` icon and an `aria-label` | `src/components/portal/connector-instances/row-menu.tsx` |
| Confirmation of an action | App `ConfirmDialog`, with `destructive` for a deletion; on the identities pages, app `DecisionConfirm` | `src/components/portal/connector-instances/index.tsx`, `src/components/portal/identities/decision-confirm.tsx` |
| Loading, error and empty states | App `CenteredSpinner`; app `ComingSoon` with `state="error"` and `onRetry`; kit `Empty` | `src/components/custom/definition-list.tsx` |
| Short notice after an action | Kit `toast.add` | `src/components/feedback-dialog.tsx` |
| Number, metric value or date as text | The formatters in `src/lib/format.ts` | `src/components/portal/api-tokens-view.tsx` |
| Copy button, debounced value, file download | `CopyValueButton`, `useDebouncedValue`, `downloadBlob` | `src/components/copy-value-button.tsx`, `src/hooks/use-debounced-value.ts`, `src/lib/download.ts` |
| Component test in jsdom | `vi.mock` of the client or of the query hook | `src/components/portal/api-tokens-view.test.tsx` |
| Component test in a browser | A story with `tags: ["test"]`; see `docs/testing/storybook-component-tests.md` | `src/components/alerts/alert-screens.stories.tsx` |

Obey these rules in each control:

- Do not repaint a kit component. Select its look with its props, such as `variant` and `size`. Use
  `className` for width, position and spacing.
- Give a `Calendar` in a popover the `fixedWeeks` prop. Without it, the popover changes height with the
  month.
- Take icons from `lucide-react`. Pass the icon of a `Button` in the `icon` prop, not as a child.
- Take text sizes from the roles in `src/lib/type-scale.ts` and colours from the kit tokens. `pnpm lint`
  rejects classes such as `text-[13px]` and `text-red-500`.
- Put user-facing text in `src/locales/en/translation.json` and read it with `useTranslation`. The code in
  `src/components/alerts/`, `src/components/custom/`, `src/components/portal/tenant-lens-view/` and the
  dashboard routes contains its English text. In those places, follow the file that you change.

When you report your work, name the kit or app component that you used for each UI element. For each new
control or helper, name the existing ones that you examined and say why they do not do the job.
