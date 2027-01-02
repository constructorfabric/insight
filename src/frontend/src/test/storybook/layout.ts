function boxesOverlap(a: DOMRect, b: DOMRect): boolean {
  return (
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
  );
}

export function expectNothingOverlaps(
  subject: Element,
  elements: readonly Element[],
  describe: (element: Element) => string
): void {
  const box = subject.getBoundingClientRect();
  for (const element of elements) {
    const other = element.getBoundingClientRect();
    if (!boxesOverlap(box, other)) continue;
    throw new Error(
      `${describe(element)} is drawn over the subject: ` +
        `subject x ${box.left}–${box.right} y ${box.top}–${box.bottom}, ` +
        `other x ${other.left}–${other.right} y ${other.top}–${other.bottom}`
    );
  }
}

export function expectHorizontallyContained(
  container: Element,
  elements: readonly Element[],
  describe: (element: Element) => string
): void {
  const SLACK_PX = 1;
  const box = container.getBoundingClientRect();
  for (const element of elements) {
    const other = element.getBoundingClientRect();
    if (
      other.left >= box.left - SLACK_PX &&
      other.right <= box.right + SLACK_PX
    ) {
      continue;
    }
    throw new Error(
      `${describe(element)} spills outside its container: ` +
        `container x ${box.left}–${box.right}, ` +
        `other x ${other.left}–${other.right}`
    );
  }
}

export function expectReachableByScrolling(
  container: Element,
  element: Element,
  describe: string
): void {
  const SLACK_PX = 1;
  for (
    let node: Element | null = element;
    node && container.contains(node);
    node = node.parentElement
  ) {
    if (/auto|scroll/.test(getComputedStyle(node).overflowY)) {
      node.scrollTop = node.scrollHeight;
    }
  }
  const box = container.getBoundingClientRect();
  const inner = element.getBoundingClientRect();
  if (inner.bottom <= box.bottom + SLACK_PX) return;
  throw new Error(
    `${describe} stays below its container with every scrollable ancestor ` +
      `scrolled to the end: container y ${box.top}–${box.bottom}, ` +
      `element y ${inner.top}–${inner.bottom}`
  );
}

export function expectHorizontallyCentred(
  container: Element,
  child: Element,
  describe: string
): void {
  const SLACK_PX = 0.5;
  const box = container.getBoundingClientRect();
  const inner = child.getBoundingClientRect();
  const offset = inner.left + inner.width / 2 - (box.left + box.width / 2);
  if (Math.abs(offset) < SLACK_PX) return;
  throw new Error(
    `${describe} is ${offset}px off its container's centre: ` +
      `container x ${box.left}–${box.right}, ` +
      `child x ${inner.left}–${inner.right}`
  );
}

export const CARD_PX_AT_390 = 296;

export const CARD_PX_WIDE = 900;

export function opacityWhenHoverNone(element: Element): string | null {
  let opacity: string | null = null;

  const visit = (rules: CSSRuleList, underHoverNone: boolean): void => {
    for (const rule of rules) {
      if (rule instanceof CSSMediaRule) {
        const hoverNone = /\(hover:\s*none\)/.test(rule.media.mediaText);
        visit(rule.cssRules, underHoverNone || hoverNone);
        continue;
      }

      if (rule instanceof CSSLayerBlockRule || rule instanceof CSSSupportsRule) {
        visit(rule.cssRules, underHoverNone);
        continue;
      }

      if (!underHoverNone || !(rule instanceof CSSStyleRule)) continue;
      if (!element.matches(rule.selectorText)) continue;
      if (rule.style.opacity === "") continue;
      opacity = rule.style.opacity;
    }
  };

  for (const sheet of document.styleSheets) {
    let rules: CSSRuleList;
    try {
      rules = sheet.cssRules;
    } catch {
      continue;
    }
    visit(rules, false);
  }

  return opacity;
}
