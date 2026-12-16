import { useLayoutEffect, useState } from "react";

function scrollParent(element: HTMLElement): HTMLElement | null {
  for (let node = element.parentElement; node; node = node.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(node).overflowY)) return node;
  }
  return null;
}

function rowsOffset(table: HTMLElement | null, scroller: Element | null): number {
  const rows = table?.querySelector("tbody");
  if (!rows || !scroller) return 0;
  return rows.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
}

export function useStackedScroller(stacked: boolean) {
  const [viewport, setViewport] = useState<HTMLDivElement | null>(null);
  // INVARIANT: on a phone the table has no scroller of its own, so its rows follow the page scroll below what sits above them.
  const scroller = stacked && viewport ? scrollParent(viewport) : viewport;
  const [measuredTop, setMeasuredTop] = useState(0);
  const rowsTop = stacked ? measuredTop : 0;
  useLayoutEffect(() => {
    if (!stacked || !scroller) return;
    const measure = () => setMeasuredTop(rowsOffset(viewport, scroller));
    measure();
    if (typeof ResizeObserver === "undefined") return;
    // INVARIANT: content above the rows that changes size changes the size of the page content too.
    const observer = new ResizeObserver(measure);
    for (const child of scroller.children) observer.observe(child);
    return () => observer.disconnect();
  }, [stacked, viewport, scroller]);
  const [footerBox, setFooterBox] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    if (!stacked || !scroller || !footerBox) return;
    const pad = () => {
      scroller.style.scrollPaddingBottom = `${footerBox.offsetHeight}px`;
    };
    pad();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(pad);
    observer?.observe(footerBox);
    return () => {
      observer?.disconnect();
      scroller.style.scrollPaddingBottom = "";
    };
  }, [stacked, scroller, footerBox]);
  return { scroller, rowsTop, setViewport, setFooterBox };
}
