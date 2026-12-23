import type {
  ConnectorAction,
  InstanceStatus,
} from "@/api/connector-health-client";
import { CONNECTORS_BASE, ConnectorsApiError } from "@/api/connectors-client";
import { fetchWithAuth } from "@/api/fetch-with-auth";

export type JsonValue =
  string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };

export interface CatalogField {
  key: string;
  title?: string | null;
  description?: string | null;
  placeholder?: string | null;
  type: "string" | "integer" | "boolean" | "array";
  items?: "string" | "integer" | null;
  required: boolean;
  secret: boolean;
  credential_route: boolean;
  default?: JsonValue;
  order?: number | null;
  format?: string | null;
  pattern?: string | null;
  network?: "url" | "host" | null;
  minimum?: number | null;
  maximum?: number | null;
  min_length?: number | null;
  max_length?: number | null;
  min_items?: number | null;
  max_items?: number | null;
}

export interface CatalogEntry {
  name: string;
  title: string;
  area: string;
  readme?: string | null;
  schedule: string[];
  ui_supported: boolean;
  bundled_connectors: { name: string; title: string }[];
  fields: CatalogField[];
}

export interface ConnectorInstance {
  connector: string;
  source_id: string;
  display_name: string;
  managed_by: "connectors-api" | "operator";
  read_only: boolean;
  revision: string | null;
  fields: Record<string, JsonValue>;
  secret_fields: Record<string, { set: boolean }>;
  bundled: string[];
  status: InstanceStatus;
  actions: ConnectorAction[];
  created_by: string | null;
  created_at: string | null;
  updated_by: string | null;
  updated_at: string | null;
}

export interface CreateInstanceBody {
  connector: string;
  display_name: string;
  fields: Record<string, JsonValue>;
}

export interface PatchInstanceBody {
  display_name?: string;
  fields?: Record<string, JsonValue | null>;
}

export type InstanceRef = Pick<
  ConnectorInstance,
  "connector" | "source_id" | "revision"
>;

const INSTANCES = `${CONNECTORS_BASE}/connectors`;

function instancePath({ connector, source_id }: InstanceRef): string {
  return `${INSTANCES}/${encodeURIComponent(connector)}/${encodeURIComponent(source_id)}`;
}

function ifMatch({ revision }: InstanceRef): Record<string, string> {
  return revision === null ? {} : { "If-Match": `"${revision}"` };
}

async function send<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetchWithAuth(url, init);
  if (!res.ok)
    throw new ConnectorsApiError(
      res.status,
      await res.json().catch(() => null)
    );
  return (res.status === 204 ? undefined : await res.json()) as T;
}

export async function getConnectorCatalog(): Promise<CatalogEntry[]> {
  const catalog = await send<{ connectors: CatalogEntry[] }>(
    `${CONNECTORS_BASE}/connector-catalog`
  );
  return catalog.connectors;
}

export async function listConnectorInstances(): Promise<ConnectorInstance[]> {
  const list = await send<{ instances: ConnectorInstance[] }>(INSTANCES);
  return list.instances;
}

export const createConnectorInstance = (body: CreateInstanceBody) =>
  send<ConnectorInstance>(INSTANCES, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });

export const patchConnectorInstance = (
  instance: InstanceRef,
  body: PatchInstanceBody
) =>
  send<ConnectorInstance>(instancePath(instance), {
    method: "PATCH",
    headers: {
      "Content-Type": "application/merge-patch+json",
      ...ifMatch(instance),
    },
    body: JSON.stringify(body),
  });

export const deleteConnectorInstance = (instance: InstanceRef) =>
  send<undefined>(instancePath(instance), {
    method: "DELETE",
    headers: ifMatch(instance),
  });
