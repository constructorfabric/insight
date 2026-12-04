import { useId, useLayoutEffect, useReducer, useRef, useState, type KeyboardEvent, type ReactNode, type Ref, type RefObject } from 'react';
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
  Skeleton,
  Text,
} from '@gears-frontx/ui-kit';

import type { CellFailureKind } from '../contract';
import styles from './frame.module.css';

/** The cell load state the root owns. The widget's own empty state is `shown` for the root. */
export type CellState = 'loading' | 'shown' | 'cannot-be-shown';

/** The root's own wordings, default English; the host language replaces them. */
export interface FrameTexts {
  loading: string;
  cannotBeShown: string;
  /**
   * The text a cell or a larger view shows in place of `cannotBeShown` for a failure of one kind, such as `request`.
   * Optional, and so is each kind; a kind without a text, or with a blank one, shows `cannotBeShown`.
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
}

export const DEFAULT_FRAME_TEXTS: Required<FrameTexts> = {
  loading: 'Loading',
  cannotBeShown: 'This widget cannot be shown',
  cannotBeShownFor: {},
  openLarger: (title) => (title ? `Open ${title} larger` : 'Open larger view'),
  close: 'Close',
  retry: 'Try again',
  retryNamed: (title) => (title ? `Try again to load ${title}` : 'Try again'),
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
  /** The kind of the failure in the cannot-be-shown state, which picks its text. */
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

/** An action the host puts on a cell or on its larger view: a button whose accessible name is `label`. */
export interface CellAction {
  label: string;
  /** With an icon the button shows the icon only, as the larger-view button does; without one it shows `label`. */
  icon?: ReactNode;
  onSelect: () => void;
  /** Receives the button, so the host can place a popup at it and give it the focus back. */
  buttonRef?: Ref<HTMLButtonElement>;
  /** Set when the button opens a menu: the button then says so with `aria-haspopup` and `aria-expanded`. */
  menu?: { open: boolean };
}

function DescriptionBadge({ text }: { text: string }) {
  return (
    <Badge variant="secondary" className={styles.description} title={text}>
      <span className={styles.descriptionText}>{text}</span>
    </Badge>
  );
}

/**
 * The line under a cell title, cut to two lines. Only when the text overflows the cut, the line is a button that shows
 * the full text and cuts it again, so keyboard and touch users can read all of it.
 */
function Subtitle({ id, text }: { id: string; text: string }) {
  const line = useRef<HTMLDivElement>(null);
  const [overflows, setOverflows] = useState(false);
  const [expanded, setExpanded] = useState(false);
  useLayoutEffect(() => {
    const element = line.current;
    // The full text never overflows, so the line keeps its button until the viewer cuts it again.
    if (!element || expanded) return undefined;
    const observer = new ResizeObserver(() => setOverflows(element.scrollHeight > element.clientHeight));
    observer.observe(element);
    return () => observer.disconnect();
  }, [expanded, text]);
  const toggle = () => setExpanded((open) => !open);
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    toggle();
  };
  // A <button> does not take the line clamp in every browser, so the clamped line itself takes the button role.
  const control = overflows ? { role: 'button', tabIndex: 0, 'aria-expanded': expanded, onClick: toggle, onKeyDown } : {};
  return (
    <CardDescription ref={line} id={id} className={styles.subtitle} title={text} {...control}>
      {text}
    </CardDescription>
  );
}

function ActionButtons({ actions }: { actions?: readonly CellAction[] }) {
  return actions?.map(({ label, icon, onSelect, buttonRef, menu }, index) => (
    <Button
      key={index}
      ref={buttonRef}
      variant="ghost"
      size="sm"
      icon={icon}
      aria-label={icon ? label : undefined}
      aria-haspopup={menu ? 'menu' : undefined}
      aria-expanded={menu?.open}
      onClick={() => onSelect()}
    >
      {icon ? null : label}
    </Button>
  ));
}

export interface LargerView {
  title: string;
  /** The larger-view widget's own line under its title; without it the overlay header shows the title alone. */
  description?: string;
  subtitle?: string;
  state: CellState;
  content?: ReactNode;
  /** Called when the overlay opens or closes; the root mounts the larger-view widget while it is open. */
  onOpenChange?: (open: boolean) => void;
  /** The element the overlay mounts in: the root's own container, or the host's `overlayContainer`. */
  container?: HTMLElement | ShadowRoot | null;
  /** The host's actions on the larger view, drawn in the overlay header under its title. */
  actions?: readonly CellAction[];
}

// @cpt-dod:cpt-frontx-dashboard-dod-dashboard-runtime-frame:p1
/**
 * The frame the dashboard root draws around every cell whose `frame` is not false: the widget's title,
 * its optional description as a badge beside the cell's actions, the loader, the cannot-be-shown state, the host's
 * actions and, only when the cell has a larger view, the button that opens it in an overlay inside the root's container.
 */
export function CellFrame({
  title,
  titleOverflow = 'wrap',
  description,
  subtitle,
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
  /** `truncate` keeps the title on one line ended in an ellipsis, with the full title as its hover title. */
  titleOverflow?: 'wrap' | 'truncate';
  /** A short text in a badge beside the cell's actions, cut with an ellipsis; without it the header shows the title alone. */
  description?: string;
  subtitle?: string;
  state: CellState;
  /** The kind of the failure in the cannot-be-shown state, which picks its text from `texts.cannotBeShownFor`. */
  failure?: CellFailureKind;
  children?: ReactNode;
  largerView?: LargerView;
  texts?: FrameTexts;
  /** The host's actions on the cell, drawn as buttons before the larger-view button. A frameless cell draws none. */
  actions?: readonly CellAction[];
}) {
  const focus = useRetryFocus(state, onRetry);
  const subtitleId = useId();
  const truncated = titleOverflow === 'truncate';
  if (!frame) {
    return (
      <div ref={focus.wrapper} tabIndex={-1} data-cell-frame="none" className={styles.frameless} aria-busy={state === 'loading' || undefined}>
        <StateBody state={state} failure={failure} texts={texts} onRetry={focus.retry} retryRef={focus.button}>
          {children}
        </StateBody>
      </div>
    );
  }
  const overlayLine = largerView?.subtitle || largerView?.description;
  const overlayBadge = largerView?.subtitle ? largerView.description : undefined;
  return (
    <Card
      ref={focus.wrapper}
      tabIndex={-1}
      // Named by its title, so focus that lands on the cell during a retry says which cell it is.
      role={title ? 'group' : undefined}
      aria-label={title || undefined}
      aria-describedby={subtitle ? subtitleId : undefined}
      data-cell-frame="card"
      className={styles.cell}
      aria-busy={state === 'loading' || undefined}
    >
      {title || subtitle || description || largerView || actions?.length ? (
        <CardHeader>
          {title ? (
            <CardTitle className={truncated ? styles.titleTruncated : undefined} title={truncated ? title : undefined}>
              {title}
            </CardTitle>
          ) : null}
          {subtitle ? <Subtitle id={subtitleId} text={subtitle} /> : null}
          {description || largerView || actions?.length ? (
            <CardAction className={styles.actions}>
              {description ? <DescriptionBadge text={description} /> : null}
              <ActionButtons actions={actions} />
              {largerView ? (
                <Dialog onOpenChange={(open) => largerView.onOpenChange?.(open)}>
                  <DialogTrigger render={<Button variant="ghost" size="sm" aria-label={texts.openLarger(title ?? '')} icon={<ExpandIcon />} />} />
                  <DialogContent size="lg" container={largerView.container ?? undefined} closeLabel={texts.close} className={styles.overlay} aria-modal="true">
                    <DialogHeader>
                      <DialogTitle>{largerView.title}</DialogTitle>
                      {overlayLine ? <DialogDescription>{overlayLine}</DialogDescription> : null}
                      {overlayBadge || largerView.actions?.length ? (
                        <div className={styles.actions}>
                          {overlayBadge ? <DescriptionBadge text={overlayBadge} /> : null}
                          <ActionButtons actions={largerView.actions} />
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
