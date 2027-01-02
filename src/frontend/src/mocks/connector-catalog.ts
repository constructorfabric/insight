import type { CatalogEntry } from "@/api/connector-instances-client";

// INVARIANT: the image build has only src/frontend. A glob with no match is empty there, and an import breaks the build.
const catalogs = import.meta.glob<CatalogEntry[]>(
  "../../../backend/services/connectors/connector-catalog.json",
  { eager: true, import: "connectors" }
);

export const MOCK_CATALOG = Object.values(catalogs)
  .flat()
  .filter(({ area }) => area !== "testing");
