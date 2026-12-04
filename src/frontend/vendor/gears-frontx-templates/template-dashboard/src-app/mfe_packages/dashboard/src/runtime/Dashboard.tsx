import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type RefObject } from 'react';

import { intlLocaleOf, kitScopeOf, type CellFailureKind, type DashboardCell, type WidgetInstance } from '../contract';
import { DashboardArea, DEFAULT_DASHBOARD_TEXTS, type DashboardTexts } from '../DashboardArea';
import { CellFrame, DEFAULT_FRAME_TEXTS, StateBody, useRetryFocus, type CellAction, type CellState, type FrameTexts } from '../frame/CellFrame';
import styles from '../frame/frame.module.css';
import { readValue, sendsRequest, SharedRequests, UNREADABLE, variablesOfBinding, type VariableValues } from './binding';
import type { CellRun, DashboardRoot, LoadOutcome, MarkPick } from './DashboardRoot';
import type { Role } from './ids';
import { escapeControls, slotOf } from './register';

/*
 * The dashboard as a React component: the single-page hosting form of the
 * dashboard root (DESIGN §3.3 Host interface). The host passes the root, a
 * dashboard id, its theme id and language; the widgets inside stay FrontX
 * MFEs, each mounted by the root's registry in its own shadow root.
 */

/** The quiet time after the last size change of a cell before its widget draws. */
const SETTLE_MS = 80;
const HIDDEN: CSSProperties = { display: 'none' };
const SLOT: CSSProperties = { display: 'flex', flex: 1, flexDirection: 'column', minBlockSize: 0 };
const PLACING_FRAME: CSSProperties = { ...SLOT, position: 'relative' };
// The loader over the slot of a framed cell or a larger view, whose slot has its size: it never paints past the slot.
const PLACING_LOADER: CSSProperties = { position: 'absolute', inset: 0, display: 'flex', flexDirection: 'column', overflow: 'hidden' };

type SlotState = CellState | 'placing' | 'reloading';
const frameStateOf = (state: SlotState): CellState => (state === 'placing' || state === 'reloading' ? 'shown' : state);

/** The slot whose actions the root asks the host for: the widget instance a cell or its larger view shows. */
export interface CellActionTarget {
  dashboardId: string;
  widgetId: string;
  role: Role;
}

export interface DashboardProps {
  root: DashboardRoot;
  dashboardId: string;
  /** The host theme id, published unchanged to the widgets. */
  theme: string;
  /** The host language, published unchanged to the widgets. */
  language: string;
  texts?: { dashboard?: DashboardTexts; frame?: FrameTexts };
  /**
   * The variable values the requests take, by variable name, owned by the host (for example its own period control
   * or the product's URL). A request that names a variable missing here, or whose value is not a string, a finite
   * number or a boolean, fails its cell. A change of a value re-runs only the cells whose request names it. Under the
   * root option `keepWhileReloading`, a change during a reload waits until the new file loads.
   */
  variables?: VariableValues;
  /**
   * The element the larger-view overlay mounts in; without it, the dashboard's own element. A host whose page content
   * sits in its own stacking context, under a fixed sidebar for example, passes `document.body`. The overlay then takes
   * its kit theme scope (`data-theme`) and `lang` from that element and its ancestors, not from the dashboard.
   */
  overlayContainer?: HTMLElement | null;
  /**
   * The host's own actions on a cell and on its larger view, drawn as buttons beside the frame's own. The root asks on
   * each render of a framed cell, and of a larger view while it is open; an empty list draws none.
   */
  cellActions?: (target: CellActionTarget) => readonly CellAction[];
  /**
   * Gets each mark a viewer picks in a chart whose render sets `drill_down` to `host`, with the cell or larger view it
   * came from. What follows (a view of the rows behind the mark, a navigation) is the host's.
   */
  onMarkPick?: (pick: MarkPick) => void;
}

export function Dashboard({ root, dashboardId, theme, language, texts, variables, overlayContainer, cellActions, onMarkPick }: DashboardProps) {
  // Both values are on the domain before any cell mounts: a layout effect runs before the cells' own effects.
  useLayoutEffect(() => root.publish(theme, language), [root, theme, language]);
  // The host may pass a new function on every render: the listener stays and calls the latest one.
  const picks = useRef(onMarkPick);
  picks.current = onMarkPick;
  useEffect(() => root.onPick((pick) => picks.current?.(pick)), [root]);
  const [outcome, setOutcome] = useState<{ id: string; reloads: number; root: DashboardRoot; outcome: LoadOutcome }>();
  const [reloads, setReloads] = useState(0);
  const [container, setContainer] = useState<HTMLElement | null>(null);
  const previous = useRef<string | undefined>(undefined);
  // Under keepWhileReloading, true from a reload until its load shows: the kept cells hold their variable re-runs till then.
  const reloading = useRef(false);

  // A reload of the root drops the shown dashboard and loads it again.
  useEffect(
    () =>
      root.onReload(() => {
        if (root.keepWhileReloading) reloading.current = true;
        setReloads((count) => count + 1);
      }),
    [root],
  );
  useEffect(() => {
    let current = true;
    let settled = false;
    const load = root.load(dashboardId);
    void load.then(() => (settled = true), () => (settled = true));
    void load
      .catch((error: unknown): LoadOutcome => {
        // The first two lines of the error, escaped like the root's own lines: a stack or an id must not fake another line.
        console.error(`[dashboard] ${escapeControls(`dashboard ${dashboardId} cannot be shown: ${String(error).split('\n').slice(0, 2).join(' ')}`)}`);
        return { ok: false };
      })
      .then((result) => current && setOutcome({ id: dashboardId, reloads, root, outcome: result }));
    // A new dashboard id unregisters the generated extensions of the one before; leaving keeps them for a return.
    if (previous.current !== undefined && previous.current !== dashboardId) void root.release(previous.current);
    previous.current = dashboardId;
    return () => {
      current = false;
      // Unmounting while loading discards the load: the next mount starts a new one.
      if (!settled) root.forget(dashboardId, load);
    };
  }, [root, dashboardId, reloads]);

  const ofThisId = outcome?.id === dashboardId ? outcome : undefined;
  const loaded = ofThisId?.reloads === reloads ? ofThisId.outcome : undefined;
  // Under keepWhileReloading the dashboard shown before a reload stays, under the same key, until the new file loads.
  const shown = loaded !== undefined || root.keepWhileReloading ? ofThisId : undefined;
  // A layout effect, so the flag is down before the cells' own effects of the commit that shows the load.
  useLayoutEffect(() => {
    if (loaded !== undefined) reloading.current = false;
  }, [loaded]);
  const frameTexts = texts?.frame ?? DEFAULT_FRAME_TEXTS;
  return (
    <div data-theme={kitScopeOf(theme)} lang={intlLocaleOf(language)} ref={setContainer} style={{ display: 'contents' }}>
      <div ref={(element) => root.attach(element)} style={HIDDEN} />
      {shown?.outcome.ok ? (
        <LoadedDashboard
          key={dashboardId}
          root={root}
          dashboardId={dashboardId}
          loaded={shown.outcome}
          loadedBy={shown.root}
          texts={texts?.dashboard}
          frameTexts={frameTexts}
          container={overlayContainer ?? container}
          values={variables}
          cellActions={cellActions}
          reloading={reloading}
        />
      ) : (
        <DashboardArea failed={loaded !== undefined} renderCell={() => null} texts={texts?.dashboard ?? DEFAULT_DASHBOARD_TEXTS} />
      )}
    </div>
  );
}

function LoadedDashboard({
  root,
  dashboardId,
  loaded,
  loadedBy,
  texts,
  frameTexts,
  container,
  values: given,
  cellActions,
  reloading,
}: {
  root: DashboardRoot;
  dashboardId: string;
  loaded: Loaded;
  /** The root that loaded `loaded`: a new root shows the dashboard it loaded before until its own load ends. */
  loadedBy: DashboardRoot;
  texts?: DashboardTexts;
  frameTexts: FrameTexts;
  container: HTMLElement | null;
  values?: VariableValues;
  cellActions?: DashboardProps['cellActions'];
  reloading: RefObject<boolean>;
}) {
  // One set of held shared answers per load of the dashboard: a reload under keepWhileReloading by the same root that
  // serves the same requests keeps it, and with it every cell whose widget stays the same.
  const requestsKey = useMemo(() => keyOfRequests(loaded.dashboard.requests), [loaded]);
  // `requestsKey` stands for the requests of `loaded`.
  const shared = useMemo(() => new SharedRequests(loaded.dashboard.requests ?? {}, root.host, root.origin), [requestsKey, loadedBy, root]);
  const plain = given !== null && typeof given === 'object' ? given : NO_VALUES;
  const names = namesOf(plain);
  // Values whose names cannot be listed are unreadable as a whole, and every such object is the same unreadable
  // values: the cells that name a variable fail, and the next readable values run them again.
  const values = names === undefined ? UNREADABLE_VALUES : plain;
  // The host may pass a new object with the same values on every render: the key stands for the values themselves.
  const valuesKey = names === undefined ? 'unreadable' : keyOfValues(values, names);
  // `valuesKey` stands for `values`.
  const current = useMemo(() => values, [valuesKey]);
  // The running cells and larger views by widget id, unique on a dashboard that passed the layout checks; a closed
  // larger view has none.
  const runs = useRef(new Map<string, CellRun>()).current;
  // Every shared request a live cell or a larger view names is sent once per built request, as soon as the values are
  // known, not on the first widget that asks. At load that covers every cell and larger view, open or closed; on a
  // variable change only the slots with a live run (an open cell or an open larger view), so a closed larger view asks
  // for the new values when it opens. A slot that failed its registration, or whose run has ended (a fallback), sends
  // nothing. The cells' own effects run first, so a run ended before this commit is skipped.
  // The load and the held answers last prefetched for: a new `loaded` or `root` without a remount is a load again, also
  // when a reload under keepWhileReloading keeps the held answers.
  const prefetched = useRef<{ loaded: typeof loaded; shared: SharedRequests } | null>(null);
  useEffect(() => {
    const atLoad = prefetched.current?.loaded !== loaded || prefetched.current.shared !== shared;
    prefetched.current = { loaded, shared };
    // A load is a retry: a held answer that failed goes out again. The cells that run again ask for it only after this.
    if (atLoad) shared.forgetFailures();
    loaded.dashboard.layout.cells.forEach((cell, index) => {
      for (const [widget, role] of [[cell.widget, 'cell'], [cell.larger_view, 'larger_view']] as const) {
        const run = widget && runs.get(widget.id);
        if (!widget || loaded.failed.has(slotOf(index, role)) || run?.ended() || (!atLoad && !run)) continue;
        const source = (root.bindingOf(widget, undefined) as { source?: unknown } | undefined)?.source;
        if (typeof source === 'string' && shared.has(source)) void shared.get(source, current).catch(() => undefined);
      }
    });
    // `valuesKey` stands for `current`.
  }, [loaded, root, runs, shared, valuesKey]);
  // A retry runs the failed cell's binding again the way a variable change does, with the current values. For a shared
  // request it first drops the held failed answer, then re-runs every live run on that same shared request whose
  // request failed or that still waits on the dropped answer (a cell still mounting has not reported it yet), so the
  // request goes out once for all of them and each shows the new answer. A run with a good answer is left alone.
  const retry = (widgetId: string) => {
    const run = runs.get(widgetId);
    if (!run?.requestFailed()) return;
    const { source } = run;
    const dropped = source === undefined ? undefined : shared.forgetFailure(source, current);
    const affected = (other: CellRun) => other.source === source && (other.requestFailed() || (dropped !== undefined && other.waitsOn(dropped)));
    for (const other of [...runs.values()]) if (other === run || (source !== undefined && affected(other))) other.rerun(current);
  };
  return (
    <DashboardArea
      layout={loaded.dashboard.layout}
      texts={texts ?? DEFAULT_DASHBOARD_TEXTS}
      renderCell={(cell, index) => (
        <Cell root={root} dashboardId={dashboardId} loaded={loaded} reloading={reloading} cell={cell} index={index} shared={shared} values={current} texts={frameTexts} container={container} runs={runs} retry={retry} cellActions={cellActions} />
      )}
    />
  );
}

const NO_VALUES: VariableValues = {};

/** The requests as their text, or the requests themselves when they cannot be read: then each load has its own key. */
const keyOfRequests = (requests: unknown): unknown => {
  try {
    return JSON.stringify(requests ?? {});
  } catch {
    return requests;
  }
};

/**
 * The names the host's values carry, enumerable or not, or nothing when listing them throws (a Proxy). The listing
 * reads no property, so a value whose read throws fails only the cells whose request names it.
 */
const namesOf = (values: VariableValues) => {
  try {
    return Object.getOwnPropertyNames(values);
  } catch {
    return undefined;
  }
};

const unreadable = () => {
  throw new Error('unreadable');
};
/** Values every read of which throws: each variable a request names then fails its cells as one that cannot be read. */
const UNREADABLE_VALUES: VariableValues = new Proxy({}, { get: unreadable, has: unreadable, ownKeys: unreadable, getOwnPropertyDescriptor: unreadable });

/**
 * A key for the values of these names that tells every given value apart, by its type and text: a missing name, a
 * string "1" and a number 1, and a NaN all give different keys; any object or function gives one key per kind, as none
 * is a valid value, and so does a value that cannot be read, which fails only the cells whose request names it.
 */
const keyOfValues = (values: VariableValues, names: readonly string[]) =>
  JSON.stringify(
    [...names].sort().map((name) => {
      const read = readValue(values, name);
      if (read === UNREADABLE) return [name, 'unreadable'];
      if (!read) return [name];
      const { value } = read;
      // An object or a function is never a valid value: its kind is enough, and reading its text could throw.
      if (typeof value === 'function' || (value !== null && typeof value === 'object')) return [name, typeof value];
      // Only primitives and null reach here, and their text never runs host code.
      return [name, typeof value, String(value)];
    }),
  );

type Loaded = Extract<LoadOutcome, { ok: true }>;

/** Runs a widget through the root and gives back its state and the element that holds its container. */
function useWidget(
  root: DashboardRoot,
  dashboardId: string,
  loaded: Loaded,
  reloading: RefObject<boolean>,
  widget: WidgetInstance,
  role: Role,
  failure: string | undefined,
  shared: SharedRequests,
  values: VariableValues,
  runs: Map<string, CellRun>,
) {
  // The run follows the widget's content: a reload under keepWhileReloading that serves the same widget keeps the run.
  const widgetKey = useMemo(() => JSON.stringify(widget), [widget]);
  // `widgetKey` stands for `widget`.
  const instance = useMemo(() => widget, [widgetKey]);
  // `loaded` stands for the types the root holds: a cell shown before a new root loaded its file reads its binding again.
  const binding = useMemo(() => root.bindingOf(instance, failure), [root, instance, failure, loaded]);
  // The first state the root reports, so a cell that sends no request never draws the loader, not even for one frame.
  const [state, setState] = useState<SlotState>(() => (sendsRequest(binding) ? 'loading' : 'shown'));
  // A new load of the dashboard is a retry for a cell that cannot be shown: a cell kept across a reload runs again.
  const [attempt, setAttempt] = useState({ loaded, count: 0 });
  if (attempt.loaded !== loaded) setAttempt({ loaded, count: state === 'cannot-be-shown' ? attempt.count + 1 : attempt.count });
  // True while the cannot-be-shown state came from a failed data request: the frame then offers a retry.
  const [retryable, setRetryable] = useState(false);
  // The kind of the failure while the cell is cannot-be-shown, for the frame's text.
  const [failureKind, setFailureKind] = useState<CellFailureKind>();
  const [placement, setPlacement] = useState<{ container: HTMLElement; placed: () => void }>();
  const slot = useRef<HTMLDivElement>(null);
  const run = useRef<CellRun>(undefined);
  const latest = useRef(values);
  latest.current = values;
  // Only a change of a variable this widget's request names re-runs it: the values of those variables are its key.
  const dependsOn = binding ? variablesOfBinding(binding, shared) : [];
  const dependencyKey = keyOfValues(values, dependsOn);
  // The key the cell last ran with: StrictMode runs this effect twice on mount, and the second run, with the same key,
  // must not re-run the cell. The root's own `latest` check covers a re-run the first show has not started yet.
  const ranWith = useRef(dependencyKey);
  useEffect(() => {
    ranWith.current = dependencyKey;
    const cell = root.runCell({
      dashboardId,
      widget: instance,
      role,
      failure,
      shared,
      values: latest.current,
      update: (change) => {
        if (!('state' in change)) return setPlacement(change);
        // INVARIANT: a kept drawing stays until the new one draws, so a placing after a reloading keeps the reloading state.
        setState((shown) => (shown === 'reloading' && change.state === 'placing' ? shown : change.state));
        setRetryable(change.state === 'cannot-be-shown' && change.retry === true);
        setFailureKind(change.state === 'cannot-be-shown' ? change.kind : undefined);
      },
    });
    run.current = cell;
    runs.set(instance.id, cell);
    return () => {
      run.current = undefined;
      if (runs.get(instance.id) === cell) runs.delete(instance.id);
      cell.leave();
    };
    // `attempt.count` starts a new run of a cell that could not be shown; a new run takes the current values.
  }, [root, dashboardId, instance, role, failure, shared, runs, attempt.count]);
  // A variable change during a reload waits for the new load: a cell that the load changes then runs once, with its new widget.
  useEffect(() => {
    if (reloading.current || ranWith.current === dependencyKey) return;
    ranWith.current = dependencyKey;
    run.current?.rerun(latest.current);
    // `loaded` runs a re-run that waited for the load.
  }, [dependencyKey, loaded, reloading]);
  // The domain mounts the container under its own hidden root; the cell takes it once it shows.
  useEffect(() => {
    const target = slot.current;
    if (state === 'loading' || state === 'cannot-be-shown' || !placement || !target) return undefined;
    if (placement.container.parentElement !== target) target.appendChild(placement.container);
    // The kit Grid settles the cell's span after its first layout; the widget draws once the slot keeps its size.
    let timer = setTimeout(placement.placed, SETTLE_MS);
    const observer = new ResizeObserver(() => {
      clearTimeout(timer);
      timer = setTimeout(placement.placed, SETTLE_MS);
    });
    observer.observe(target);
    return () => {
      clearTimeout(timer);
      observer.disconnect();
    };
  }, [state, placement]);
  return { state, slot, retryable, failureKind, loader: sendsRequest(binding) };
}

function Cell({
  root,
  dashboardId,
  loaded,
  reloading,
  cell,
  index,
  shared,
  values,
  texts,
  container,
  runs,
  retry,
  cellActions,
}: {
  root: DashboardRoot;
  dashboardId: string;
  /** The load whose cells the dashboard shows. */
  loaded: Loaded;
  reloading: RefObject<boolean>;
  cell: DashboardCell;
  index: number;
  shared: SharedRequests;
  values: VariableValues;
  texts: FrameTexts;
  container: HTMLElement | null;
  runs: Map<string, CellRun>;
  retry: (widgetId: string) => void;
  cellActions?: DashboardProps['cellActions'];
}) {
  const { state, slot, retryable, failureKind, loader } = useWidget(root, dashboardId, loaded, reloading, cell.widget, 'cell', loaded.failed.get(slotOf(index, 'cell')), shared, values, runs);
  const [open, setOpen] = useState(false);
  // A frameless cell has no button to open a larger view; one that names a larger view failed its registration.
  const frame = cell.frame !== false;
  const larger = frame ? cell.larger_view : undefined;
  const largerTitle = larger?.title ?? cell.widget.title ?? '';
  return (
    <CellFrame
      frame={frame}
      title={cell.widget.title}
      titleOverflow={cell.widget.title_overflow}
      description={cell.widget.description}
      subtitle={cell.widget.subtitle}
      state={frameStateOf(state)}
      failure={failureKind}
      texts={texts}
      onRetry={retryable ? () => retry(cell.widget.id) : undefined}
      actions={frame ? cellActions?.({ dashboardId, widgetId: cell.widget.id, role: 'cell' }) : undefined}
      largerView={
        larger
          ? {
              title: largerTitle,
              description: larger.description,
              subtitle: larger.subtitle,
              // The larger view draws its own states inside the overlay.
              state: 'shown',
              content: open ? (
                <LargerView
                  root={root}
                  dashboardId={dashboardId}
                  loaded={loaded}
                  reloading={reloading}
                  widget={larger}
                  title={largerTitle}
                  failure={loaded.failed.get(slotOf(index, 'larger_view'))}
                  shared={shared}
                  values={values}
                  texts={texts}
                  runs={runs}
                  retry={retry}
                />
              ) : null,
              onOpenChange: setOpen,
              container,
              actions: open ? cellActions?.({ dashboardId, widgetId: larger.id, role: 'larger_view' }) : undefined,
            }
          : undefined
      }
    >
      <WidgetSlot state={state} slot={slot} texts={texts} loader={loader} frameless={!frame} />
    </CellFrame>
  );
}

function LargerView({
  root,
  dashboardId,
  loaded,
  reloading,
  widget,
  title,
  failure,
  shared,
  values,
  texts,
  runs,
  retry,
}: {
  root: DashboardRoot;
  dashboardId: string;
  loaded: Loaded;
  reloading: RefObject<boolean>;
  widget: WidgetInstance;
  /** The overlay's title, for the retry button's name. */
  title: string;
  failure?: string;
  shared: SharedRequests;
  values: VariableValues;
  texts: FrameTexts;
  runs: Map<string, CellRun>;
  retry: (widgetId: string) => void;
}) {
  const { state, slot, retryable, failureKind, loader } = useWidget(root, dashboardId, loaded, reloading, widget, 'larger_view', failure, shared, values, runs);
  const shown = frameStateOf(state);
  // Inside the dialog too, a retry keeps focus in place: on this wrapper while it loads, then on the new button or here.
  const focus = useRetryFocus(shown, retryable ? () => retry(widget.id) : undefined);
  return (
    <div ref={focus.wrapper} tabIndex={-1} style={SLOT}>
      <StateBody state={shown} failure={failureKind} texts={texts} onRetry={focus.retry} title={title} retryRef={focus.button}>
        <WidgetSlot state={state} slot={slot} texts={texts} loader={loader} />
      </StateBody>
    </div>
  );
}

/**
 * The element the widget's container goes into. While the root places it (`placing`), the slot already has its
 * full size so the widget draws at the cell's size, but stays hidden until render_widget has gone out: under the
 * cell's loader when the cell waits for a request (`loader`), and under nothing when it sends none. A frameless cell
 * has no height before its widget draws, so its loader stays in the flow above the slot and keeps the cell's place.
 * While the cell runs again under keepWhileReloading (`reloading`), the slot shows the widget's last drawing, dimmed
 * and busy, under no loader.
 */
function WidgetSlot({ state, slot, texts, loader, frameless = false }: { state: SlotState; slot: RefObject<HTMLDivElement | null>; texts: FrameTexts; loader: boolean; frameless?: boolean }) {
  const placing = state === 'placing';
  const reloading = state === 'reloading';
  const loading = placing && loader ? <StateBody state="loading" texts={texts} /> : null;
  return (
    <div style={PLACING_FRAME} aria-busy={reloading || undefined}>
      {frameless ? loading : null}
      <div ref={slot} style={placing ? { ...SLOT, visibility: 'hidden' } : SLOT} className={placing ? styles.placing : reloading ? styles.reloading : undefined} />
      {loading && !frameless ? <div style={PLACING_LOADER}>{loading}</div> : null}
    </div>
  );
}

