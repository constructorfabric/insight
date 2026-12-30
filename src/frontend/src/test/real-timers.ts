import { cleanup } from "@testing-library/react";
import { vi } from "vitest";

// WORKAROUND: jsdom 31 runs animation frames on `setTimeout`. A frame dropped with the fake clock
// leaves the window with no later frame, so every later popup that opens on a frame stays shut.
export function restoreRealTimers() {
  if (vi.isFakeTimers()) {
    cleanup();
    vi.runAllTimers();
  }
  vi.useRealTimers();
}
