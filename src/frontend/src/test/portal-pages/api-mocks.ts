import { vi } from "vitest";

type ImportOriginal = <T>() => Promise<T>;

export async function customClientMock(importOriginal: ImportOriginal) {
  const actual = await importOriginal<typeof import("@/api/custom-client")>();

  return {
    ...actual,
    fetchFolders: vi.fn(),
    fetchDashboards: vi.fn(),
    fetchPins: vi.fn(),
    fetchTags: vi.fn(),
    fetchDashboardRead: vi.fn(),
  };
}
