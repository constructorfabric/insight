import { Component, isValidElement, useCallback, useId, useLayoutEffect, useReducer, useRef, useState, type ReactElement, type ReactNode, type Ref, type RefObject } from 'react';
import { ExpandIcon } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Skeleton,
  Text,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from '@gears-frontx/ui-kit';

import type { BadgeWidth, CardSize, CellFailureKind, DescriptionDisplay, NarrowActions, TitleOverflow } from '../contract';
import { escapeControls, firstLineOf } from '../runtime/register';
import styles from './frame.module.css';

/** The cell load state the root owns. The widget's own empty state is `shown` for the root. */
export type CellState = 'loading' | 'shown' | 'cannot-be-shown';

/** The root's own wordings, default English; the host language replaces them. */
export interface FrameTexts {
  loading: string;
  cannotBeShown: string;
  /**
   * The text a cell or a larger view shows in place of `cannotBeShown` for a failure of one kind, the kind of the
   * `onFailure` report, such as `request`. Optional, and so is each kind; a kind without a text, or with a blank one,
   * shows `cannotBeShown`.
   */
  cannotBeShownFor?: Partial<Record<CellFailureKind, string>>;
  openLarger: (title: string) => string;
  close: string;
  /**
   * The text of the button under the cannot-be-shown text of a cell whose data request failed, and its accessible name
   * in a cell without a title. Optional, so texts written before it still type-check; without it, or blank, the default.
   */
  retry?: string;
  /**
   * The accessible name of that button in a cell with a title, from the title; it starts with the `retry` text, so the
   * name holds what the button shows. Without it the default, unless the host gives its own `retry`: then the name is
   * that text alone, so the name never mixes two languages. A blank result gives the plain name.
   */
  retryNamed?: (title: string) => string;
  /** The accessible name of a cut description's or subtitle's popover in a cell without a title. Optional; without it the default. */
  description?: string;
}

export const DEFAULT_FRAME_TEXTS: Required<FrameTexts> = {
  loading: 'Loading',
  cannotBeShown: 'This widget cannot be shown',
  cannotBeShownFor: {},
  openLarger: (title) => (title ? `Open ${title} larger` : 'Open larger view'),
  close: 'Close',
  retry: 'Try again',
  retryNamed: (title) => (title ? `Try again to load ${title}` : 'Try again'),
  description: 'Description',
};

/** The cannot-be-shown text of a failure of this kind: the kind's own text when the host gives one, else the plain one. */
function cannotBeShownText(texts: FrameTexts, failure: CellFailureKind | undefined) {
  const own = failure === undefined ? undefined : texts.cannotBeShownFor?.[failure];
  return own?.trim() ? own : texts.cannotBeShown;
}

/** The retry button's visible text and accessible name in a cell with this title (empty for none). */
export function retryTexts(texts: FrameTexts, title: string) {
  const text = texts.retry?.trim() ? texts.retry : DEFAULT_FRAME_TEXTS.retry;
  const named = texts.retryNamed ?? (texts.retry?.trim() ? undefined : DEFAULT_FRAME_TEXTS.retryNamed);
  const name = title.trim() && named ? named(title) : '';
  return { text, name: name.trim() ? name : text };
}

/**
 * Keeps the keyboard user's place across a retry: activating the button switches the cell to loading, which removes
 * the button. While it loads, focus that fell out goes to the wrapper (`tabIndex={-1}`); when the retry fails again it
 * goes to the new button, and when the widget shows it stays on the wrapper. Focus the viewer moved elsewhere is left
 * alone, on the host page too when the dashboard sits in a shadow root. A retry that changes nothing ends there, so a
 * later change of the cell never moves focus.
 */
export function useRetryFocus(state: CellState, onRetry: (() => void) | undefined) {
  const wrapper = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  // 'asked' from a retry until the commit it causes, 'loading' while the loading that retry started lasts.
  const pending = useRef<'no' | 'asked' | 'loading'>('no');
  const seen = useRef(state);
  // The retry commits even when it changes no state, so the effect can end an 'asked' that nothing followed.
  const [, settle] = useReducer((count: number) => count + 1, 0);
  useLayoutEffect(() => {
    const changed = seen.current !== state;
    seen.current = state;
    const element = wrapper.current;
    if (pending.current === 'no') return;
    if (!element || (!changed && pending.current === 'asked')) {
      pending.current = 'no';
      return;
    }
    if (!changed) return;
    // In a shadow root `root.activeElement` is null while focus is on a host-page control: the document tells
    // whether focus fell out, and only then is it lost.
    const outer = element.ownerDocument.activeElement;
    const lost = !outer || outer === element.ownerDocument.body;
    const active = lost ? null : (element.getRootNode() as Document | ShadowRoot).activeElement;
    if (state === 'loading' && pending.current === 'asked') {
      pending.current = 'loading';
      if (lost) element.focus();
      return;
    }
    pending.current = 'no';
    if (!lost && active !== element) return;
    if (state === 'cannot-be-shown' && button.current) button.current.focus();
    else element.focus();
  });
  const retry = onRetry
    ? () => {
        pending.current = 'asked';
        onRetry();
        settle();
      }
    : undefined;
  return { wrapper, button, retry };
}

/** The element a `useUnmountedFocus` watches: a ref the frame keeps, or a node in its state (the larger view's dialog, which can open on its own internal state). */
type FocusAnchor = RefObject<HTMLElement | null> | HTMLElement | null;

const anchored = (anchor: FocusAnchor): HTMLElement | null => (anchor !== null && 'current' in anchor ? anchor.current : (anchor as HTMLElement | null));

/**
 * Keeps the keyboard user's place when the control they were on inside `wrapper` leaves the page while focused (a
 * host action whose list emptied): focus then falls out to the document with no event, and a keyboard user lands at
 * the top of the page. Focus goes to `to`, the wrapper by default, once, while it is out and the removed control is
 * gone. Focus the viewer moved elsewhere is left alone, as `useRetryFocus` leaves it: a move out of the wrapper is a
 * `focusout`, which a removal is not. Chromium says that about a removal too: it fires `focusout` on a focused
 * element it removes, with nowhere to go, and the event runs while the removal goes on, so the page cannot tell
 * removal from a move yet. The forget waits a microtask, until the page tells whether the control left it: one that
 * left stays remembered for the restore below, which reads the memory in the commit that removes it, before the
 * microtask runs; one the viewer moved away from, still on the page, is forgotten. jsdom fires no `focusout` on a
 * removal, so there the memory is only ever a `focusin` one. A control inside a widget's shadow root is safe the
 * same way: the focus event names its host, which stays on the page.
 *
 * The memory holds focus the wrapper itself holds, never focus the viewer moved to the host page: a forget reads its
 * event while it dispatches, before the wait, because an event read after the dispatch can name the shadow host in
 * place of the control inside the tree, and then a move out of the wrapper is never cleared; the restore keeps only
 * the active element the wrapper contains, so a move the page made before a removal is not followed either. It reads
 * that element from the tree the wrapper belongs to, its shadow root when the dashboard sits in one, because the
 * document's activeElement is then the outer host while focus is inside the dashboard, and a render would store the
 * host in place of the control and lose the restore.
 */
function useUnmountedFocus(anchor: FocusAnchor, to?: (wrapper: HTMLElement) => HTMLElement | null) {
  const last = useRef<Element | null>(null);
  // The control inside the wrapper focus last moved to, from the focus events themselves: the commit that removes it
  // runs with the document already reporting focus as fallen out. The effect runs on every render and follows a node
  // the anchor state took or dropped, so a popup that mounts on its own internal state gets the listeners too.
  useLayoutEffect(() => {
    const element = anchored(anchor);
    if (!element) return undefined;
    const remember = (event: FocusEvent) => {
      last.current = event.target instanceof Element ? event.target : null;
    };
    const forgot = (event: FocusEvent) => {
      // The event is read while it dispatches: read after it, in the wait below, a target inside a shadow tree no
      // longer names the control, and the forget would then never clear the memory of a move out of the wrapper.
      const control = event.target;
      const moved = event.relatedTarget;
      queueMicrotask(() => {
        if (control instanceof Element && !control.isConnected) return;
        // The memory may have moved on while this forget waited: only the control that lost focus is its own to clear.
        if (last.current !== control) return;
        if (!(moved instanceof Node) || !element.contains(moved)) last.current = null;
      });
    };
    element.addEventListener('focusin', remember);
    element.addEventListener('focusout', forgot);
    return () => {
      element.removeEventListener('focusin', remember);
      element.removeEventListener('focusout', forgot);
    };
  });
  useLayoutEffect(() => {
    const element = anchored(anchor);
    if (!element) return;
    const gone = last.current;
    const owner = element.ownerDocument;
    // The document's activeElement is the outer host while focus is inside the dashboard's shadow root, so the tree
    // the wrapper itself belongs to tells where focus is now.
    const active = (element.getRootNode() as Document | ShadowRoot).activeElement;
    if (!gone || gone === active) return;
    // Only focus the wrapper holds stays remembered: focus the viewer moved to the host page is not the wrapper's to
    // restore, and a memory of it would pull focus back when the host removes that control.
    last.current = active && element.contains(active) ? active : null;
    // Whether focus fell out of the dashboard at all is the document's question: the tree's own activeElement is null
    // whenever focus sits anywhere outside it, on a control of the host page too, whose focus the restore must leave
    // alone. The document names the outer host while focus is inside a shadow tree of the dashboard, which counts as
    // focus the dashboard holds, and nothing, or the body, once the control that held it is gone.
    const outer = owner.activeElement;
    if ((!outer || outer === owner.body) && !gone.isConnected) (to?.(element) ?? element).focus();
  });
}

/**
 * The body of a cell or of the larger view in one state: a loader announced as a status, the cannot-be-shown text, or
 * the widget. With `onRetry` the cannot-be-shown text gets a retry button under it (only a failed data request passes it).
 */
export function StateBody({
  state,
  failure,
  texts,
  children,
  onRetry,
  title = '',
  retryRef,
}: {
  state: CellState;
  /** The kind of the failure in the cannot-be-shown state, which picks its text from `texts.cannotBeShownFor`. */
  failure?: CellFailureKind;
  texts: FrameTexts;
  children?: ReactNode;
  onRetry?: () => void;
  /** The cell's title, for the retry button's name; empty for a cell without one. */
  title?: string;
  retryRef?: RefObject<HTMLButtonElement | null>;
}) {
  if (state === 'loading') {
    return (
      <div className={styles.loading} role="status" aria-label={texts.loading}>
        <Skeleton className={styles.skeletonLine} />
        <Skeleton className={styles.skeletonBlock} />
      </div>
    );
  }
  if (state === 'cannot-be-shown') {
    const text = (
      <Text tone="muted" render={<p />} className={styles.cannot}>
        {cannotBeShownText(texts, failure)}
      </Text>
    );
    if (!onRetry) return text;
    const retry = retryTexts(texts, title);
    return (
      <div className={styles.cannotRetry}>
        {text}
        <Button ref={retryRef} variant="outline" size="sm" onClick={onRetry} aria-label={retry.name === retry.text ? undefined : retry.name}>
          {retry.text}
        </Button>
      </div>
    );
  }
  return <div className={styles.widget}>{children}</div>;
}

/** An action the host puts on a cell or on its larger view, drawn by the frame as a kit button. */
export interface CellAction {
  /** Unique within its cell or larger view: the button's React key. */
  id: string;
  /** The button's text, or with `icon` its accessible name; its tooltip either way. In the host language. */
  label: string;
  /**
   * A string, a number, an element (for example a lucide-react icon) or a non-empty list of those: the button then
   * shows the icon only. A boolean, null, undefined or an empty string is no icon, so `icon: cond && <Icon />` works
   * while `cond` is a boolean; a number 0 (`count && <Icon />` with no items) is an icon, and the button draws the
   * digit 0: guard with a boolean, `count > 0 && <Icon />`.
   */
  icon?: ReactElement | string | number | boolean | null | readonly (ReactElement | string | number)[];
  /** Runs when the viewer activates the button, with its item as `this`; the host's own closure knows the cell. */
  onSelect: () => void;
  /** Receives the button, so the host can place a popup at it and give it the focus back. */
  buttonRef?: Ref<HTMLButtonElement>;
  /** Set when the button opens a menu: the button then says so with `aria-haspopup` and `aria-expanded`. */
  menu?: { open: boolean };
}

const isIconPart = (value: unknown) => (typeof value === 'string' && value !== '') || typeof value === 'number' || isValidElement(value);

/** An `icon` the frame draws: a non-empty string, a number, an element, or a non-empty list of those. */
export const isIcon = (icon: unknown): boolean => isIconPart(icon) || (Array.isArray(icon) && icon.length > 0 && icon.every(isIconPart));

/** An `icon` that means no icon: the button shows its label. */
export const isNoIcon = (icon: unknown): boolean => icon === undefined || icon === null || typeof icon === 'boolean' || icon === '';

/**
 * A control whose name shows as a kit tooltip on hover and on keyboard focus, opened in `container`: an icon-only
 * control named by `name` (set on the control itself), or a text control whose label may be cut, so a sighted viewer
 * gets the whole name a screen reader reads. The tooltip is not tied to the control as its description, so a screen
 * reader hears the name once.
 */
function Named({ name, container, children }: { name: string; container?: HTMLElement | ShadowRoot | null; children: ReactElement }) {
  return (
    <Tooltip>
      <TooltipTrigger render={children} />
      <TooltipContent container={container ?? undefined}>{name}</TooltipContent>
    </Tooltip>
  );
}

/**
 * The host's actions as ghost kit buttons, each with its label in a tooltip: an action with an icon shows the icon
 * only, named by its label; a text action shows its label, cut with an ellipsis when the header is too narrow.
 */
function HostActions({ actions, container }: { actions?: readonly CellAction[]; container?: HTMLElement | ShadowRoot | null }) {
  return actions?.map((action) => {
    const { id, label, icon, buttonRef, menu } = action;
    // `onSelect` runs with its item as `this` (see `CellAction`), the way the root calls one, so an action written
    // with method syntax reads it.
    const select = () => Reflect.apply(action.onSelect, action, []);
    const popup = { ref: buttonRef, 'aria-haspopup': menu ? ('menu' as const) : undefined, 'aria-expanded': menu?.open };
    return (
      <Named key={id} name={label} container={container}>
        {isIcon(icon) ? (
          <Button {...popup} variant="ghost" size="sm" aria-label={label} icon={icon as ReactNode} onClick={select} />
        ) : (
          <Button {...popup} variant="ghost" size="sm" className={styles.textAction} onClick={select}>
            <span className={styles.textActionLabel}>{label}</span>
          </Button>
        )}
      </Named>
    );
  });
}

/**
 * Keeps a throw of the host's actions (an icon whose component throws as it renders) inside their slot: the slot then
 * draws no host action and writes one console line, and the cell and the rest of the dashboard keep working. The slot
 * tries again when its list of action ids changes.
 */
class HostActionsGuard extends Component<{ ids: string; children: ReactNode }, { failed: boolean; ids: string }> {
  state = { failed: false, ids: this.props.ids };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  static getDerivedStateFromProps(props: { ids: string }, state: { failed: boolean; ids: string }) {
    return props.ids === state.ids ? null : { failed: false, ids: props.ids };
  }

  componentDidCatch(error: unknown) {
    console.error(`[dashboard] ${escapeControls(`a host action failed as it rendered: ${firstLineOf(error, 'it threw a value that cannot be shown')}`)}`);
  }

  render() {
    return this.state.failed ? null : this.props.children;
  }
}

/** The host's actions of one slot, inside their guard. */
function GuardedActions({ actions, container }: { actions: readonly CellAction[]; container?: HTMLElement | ShadowRoot | null }) {
  return (
    <HostActionsGuard ids={JSON.stringify(actions.map(({ id }) => id))}>
      <HostActions actions={actions} container={container} />
    </HostActionsGuard>
  );
}

export interface LargerView {
  title: string;
  /** The larger-view widget's own line under its title; without it the overlay header shows the title alone. */
  description?: string;
  /** The larger-view widget's subtitle: the dialog's description, shown whole under the title and before the description. */
  subtitle?: string;
  state: CellState;
  content?: ReactNode;
  /** Called when the overlay opens or closes; the root mounts the larger-view widget while it is open. */
  onOpenChange?: (open: boolean) => void;
  /**
   * The element the overlay mounts in: the root's own container, or the host's `overlayContainer`; without it, the
   * document body. The tooltips of the larger view's actions open where the overlay mounts, here or in the document
   * body without it. The larger-view button sits in the cell header: its tooltip opens here, or in the frame's
   * `container` without it.
   */
  container?: HTMLElement | ShadowRoot | null;
  /** The host's actions on the open larger view, drawn in the overlay header under its title. */
  actions?: readonly CellAction[];
}

/**
 * A text on one line, cut with an ellipsis: the description in a badge at most 10 rem wide, or a header line (a
 * subtitle, or a title under `title_overflow` truncate) at the line's width. A text the cut shortens makes the badge or
 * the line a button that opens the whole text in a popover, by click, tap, Enter or Space, so the text is not left to a
 * mouse tooltip; Escape or a click outside closes it and focus returns to the button. A text that fits stays plain. The
 * popover is named by `name`.
 */
function CutText({ text, name, container, badge = false }: { text: string; name: string; container?: HTMLElement | ShadowRoot | null; badge?: boolean }) {
  // The measured span is a new node when the badge turns into a button and back, so the effect follows the element.
  const [label, setLabel] = useState<HTMLSpanElement | null>(null);
  const [cut, setCut] = useState(false);
  useLayoutEffect(() => {
    if (!label) return undefined;
    const measure = () => setCut(label.scrollWidth > label.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(label);
    return () => observer.disconnect();
  }, [label, text]);
  const content = (
    <span ref={setLabel} className={styles.descriptionText}>
      {text}
    </span>
  );
  if (!cut) {
    if (!badge) return content;
    return (
      <Badge variant="secondary" className={styles.description}>
        {content}
      </Badge>
    );
  }
  const trigger = badge ? (
    <Badge variant="secondary" className={`${styles.description} ${styles.descriptionButton}`} render={<button type="button" />} />
  ) : (
    <button type="button" className={`${styles.descriptionButton} ${styles.lineButton}`} />
  );
  return (
    <Popover>
      <PopoverTrigger render={trigger}>{content}</PopoverTrigger>
      <PopoverContent container={container ?? undefined} className={styles.descriptionPopover} aria-label={name}>
        {text}
      </PopoverContent>
    </Popover>
  );
}

// @cpt-dod:cpt-frontx-dashboard-dod-dashboard-runtime-frame:p1
/**
 * The frame the dashboard root draws around every cell whose `frame` is not false: the widget's title, its optional
 * subtitle, its optional description (a line under the title, or a badge beside the cell's actions), the loader, the
 * cannot-be-shown state, the host's actions and, only when the cell has a larger view, the button that opens it in an
 * overlay inside the root's container.
 */
export function CellFrame({
  title,
  titleOverflow = 'wrap',
  subtitle,
  description,
  descriptionDisplay = 'line',
  cardSize = 'sm',
  narrowActions = 'own_row',
  badgeWidth = 'shrink',
  container,
  state,
  failure,
  children,
  largerView,
  texts = DEFAULT_FRAME_TEXTS,
  frame = true,
  onRetry,
  actions,
}: {
  /** Set while the cell's data request failed: the cannot-be-shown text gets a retry button that calls it. */
  onRetry?: () => void;
  /** `false`: no card, header or larger-view button; the states and the widget sit straight in the grid cell. */
  frame?: boolean;
  title?: string;
  /** `wrap` (the default): the title wraps onto more lines. `truncate`: one line, and a cut title opens whole in a popover. */
  titleOverflow?: TitleOverflow;
  /** One line under the title, before the description line, and the cell's accessible description; a cut one opens whole in a popover. */
  subtitle?: string;
  /** A short text; without it the header shows the title alone. */
  description?: string;
  /**
   * `line` (the default): the description is a line under the title, one line with an ellipsis, the full text in its
   * title attribute. `badge`: a badge beside the cell's actions, on the title's row, so it takes 4 px of the body's height in place of the line's 24 px.
   */
  descriptionDisplay?: DescriptionDisplay;
  /** `sm` (the default) or `default`; a frameless cell starts its content where the cards of that size start theirs. */
  cardSize?: CardSize;
  /**
   * `own_row` (the default): in a header narrower than 18 rem the host's actions take a full-width row under the title.
   * `title_row`: they stay beside the title at every width.
   */
  narrowActions?: NarrowActions;
  /**
   * `shrink` (the default): beside a title the description badge narrows first, so the title keeps half of the header.
   * `whole`: the badge keeps its whole text while the title keeps 6 rem, or half of a narrower header: the title
   * wraps, or under `titleOverflow` `truncate` is cut shorter, and a subtitle is cut shorter too.
   */
  badgeWidth?: BadgeWidth;
  /**
   * The element the cell header's tooltips and popovers mount in: the root passes its own container, or the host's
   * `overlayContainer`. Without it they mount in the larger view's container, and without both in the document body,
   * outside a shadow root and outside the root's theme scope, so a host that draws `CellFrame` itself passes
   * `container` or `largerView.container`. The larger-view button's tooltip mounts in the larger view's container, or
   * in this one without it. Everything inside the open larger view mounts where its overlay does, in the larger view's
   * own container and never in this one, so a host that passes only `container` gets the overlay and its tooltips in
   * the document body.
   */
  container?: HTMLElement | ShadowRoot | null;
  state: CellState;
  /** The kind of the failure in the cannot-be-shown state, which picks its text from `texts.cannotBeShownFor`. */
  failure?: CellFailureKind;
  children?: ReactNode;
  largerView?: LargerView;
  texts?: FrameTexts;
  /**
   * The host's actions on the cell, drawn as buttons before the larger-view button, each with its label in a tooltip.
   * A frameless cell draws none.
   */
  actions?: readonly CellAction[];
}) {
  const focus = useRetryFocus(state, onRetry);
  const subtitleId = useId();
  // Focus a host action that left takes to the card; inside the open larger view, to its close control. The dialog's
  // content is in state, not in a ref: the dialog can open on its own internal state, without a render of the frame,
  // and the state update its ref callback asks for is the one that puts the listeners on it.
  useUnmountedFocus(focus.wrapper);
  const [overlay, setOverlay] = useState<HTMLDivElement | null>(null);
  const popup = useRef<HTMLDivElement>(null);
  const overlayRef = useCallback((element: HTMLDivElement | null) => {
    popup.current = element;
    setOverlay(element);
  }, []);
  // The kit's own close control is the last button of the overlay: the host's actions sit in the dialog header before
  // it, and an icon one labelled by the close text carries the first aria-label of that text, so the last match is
  // the kit's own and never a host action.
  useUnmountedFocus(overlay, (popup) => {
    const close = [...popup.querySelectorAll<HTMLButtonElement>('button')].filter((button) => button.getAttribute('aria-label') === texts.close);
    return close[close.length - 1] ?? popup;
  });
  if (!frame) {
    return (
      <div ref={focus.wrapper} tabIndex={-1} data-cell-frame="none" className={[styles.frameless, cardSize === 'default' && styles.framelessDefault].filter(Boolean).join(' ')} aria-busy={state === 'loading' || undefined}>
        <StateBody state={state} failure={failure} texts={texts} onRetry={focus.retry} retryRef={focus.button}>
          {children}
        </StateBody>
      </div>
    );
  }
  const badge = descriptionDisplay === 'badge';
  const withBadge = badge && description ? description : undefined;
  const hostActions = actions?.length ? actions : undefined;
  let headerClass: string | undefined;
  if (withBadge || hostActions) headerClass = title ? styles.badgeHeader : styles.badgeHeaderUntitled;
  if (withBadge && title && badgeWidth === 'whole') headerClass = `${headerClass} ${styles.wholeBadge}`;
  if (hostActions) headerClass = `${headerClass} ${styles.hostActionsHeader}`;
  // One rule for every tooltip and popover of the frame: the cell header's open in `container`, or in the larger view's
  // container without it; the larger-view button's opens in the larger view's container, or in `container` without it;
  // everything inside the open larger view opens where its dialog mounts, the larger view's own container.
  const inHeader = container ?? largerView?.container;
  const forLargerButton = largerView?.container ?? container;
  const openName = largerView ? texts.openLarger(title ?? '') : '';
  const cutTitle = titleOverflow === 'truncate';
  const popoverName = title?.trim() ? title : texts.description?.trim() ? texts.description : DEFAULT_FRAME_TEXTS.description;
  const larger = largerView ? (
    <Dialog onOpenChange={(open) => largerView.onOpenChange?.(open)}>
      <Named name={openName} container={forLargerButton}>
        <DialogTrigger render={<Button variant="ghost" size="sm" aria-label={openName} icon={<ExpandIcon />} />} />
      </Named>
      {/* Focus on the dialog itself, not its first action: the action's name tooltip would open on that focus and take the first Escape. */}
      <DialogContent ref={overlayRef} initialFocus={popup} size="lg" container={largerView.container ?? undefined} closeLabel={texts.close} className={styles.overlay} aria-modal="true">
        <DialogHeader>
          <DialogTitle>{largerView.title}</DialogTitle>
          {largerView.subtitle || largerView.description ? (
            <DialogDescription>
              {largerView.subtitle ? <span className={styles.overlaySubtitle}>{largerView.subtitle}</span> : null}
              {largerView.description}
            </DialogDescription>
          ) : null}
          {largerView.actions?.length ? (
            <div className={styles.overlayActions}>
              <GuardedActions actions={largerView.actions} container={largerView.container} />
            </div>
          ) : null}
        </DialogHeader>
        <div className={styles.overlayBody}>
          <StateBody state={largerView.state} texts={texts}>
            {largerView.content}
          </StateBody>
        </div>
      </DialogContent>
    </Dialog>
  ) : null;
  return (
    <Card
      ref={focus.wrapper}
      tabIndex={-1}
      // Named by its title, so focus that lands on the cell during a retry says which cell it is.
      role={title ? 'group' : undefined}
      aria-label={title || undefined}
      data-cell-frame="card"
      size={cardSize}
      className={styles.cell}
      aria-busy={state === 'loading' || undefined}
      aria-describedby={subtitle ? subtitleId : undefined}
    >
      {title || subtitle || description || largerView || hostActions ? (
        <CardHeader className={headerClass}>
          {title ? <CardTitle className={cutTitle ? styles.titleLine : undefined}>{cutTitle ? <CutText text={title} name={popoverName} container={inHeader} /> : title}</CardTitle> : null}
          {subtitle ? (
            <CardDescription id={subtitleId} className={styles.descriptionLine}>
              <CutText text={subtitle} name={popoverName} container={inHeader} />
            </CardDescription>
          ) : null}
          {description && !badge ? (
            <CardDescription className={styles.descriptionLine} title={description}>
              {description}
            </CardDescription>
          ) : null}
          {withBadge || hostActions || larger ? (
            <CardAction className={hostActions && narrowActions === 'own_row' ? `${styles.actions} ${styles.withHostActions}` : withBadge || hostActions ? styles.actions : undefined}>
              {withBadge ? <CutText badge text={withBadge} name={popoverName} container={inHeader} /> : null}
              {/* The larger view keeps one tree position with or without the host's actions, so an open one does not close when the list empties or fills. */}
              {hostActions || larger ? (
                <span className={styles.buttons}>
                  {hostActions ? <GuardedActions actions={hostActions} container={inHeader} /> : null}
                  {larger}
                </span>
              ) : null}
            </CardAction>
          ) : null}
        </CardHeader>
      ) : null}
      <CardContent className={styles.body}>
        <StateBody state={state} failure={failure} texts={texts} onRetry={focus.retry} title={title} retryRef={focus.button}>
          {children}
        </StateBody>
      </CardContent>
    </Card>
  );
}
