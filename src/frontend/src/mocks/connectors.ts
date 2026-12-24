import { createConnectorInstanceMocks } from "./connector-instances";
import { createConnectorScheduleMocks } from "./connector-schedules";
import { createConnectorSyncDemo } from "./connector-sync-demo";

export function createConnectorMocks() {
  const connections = () => instances.connections();
  const schedules = createConnectorScheduleMocks(
    undefined,
    (connector, sourceId) => {
      const connection = connections().find(
        (entry) => entry.connector === connector && entry.sourceId === sourceId
      );
      return (
        connection && {
          instance_status: connection.status,
          actions: connection.actions,
        }
      );
    }
  );
  const syncs = createConnectorSyncDemo(connections, schedules);
  const instances = createConnectorInstanceMocks(
    (connector, sourceId) =>
      schedules.read(connector, sourceId).suspension.manual,
    (connector, sourceId, createdAt) =>
      syncs.outcome({ connector, sourceId, createdAt }),
    (connection) => void syncs.start(connection)
  );
  return {
    instances,
    handlers: [...instances.handlers, ...syncs.handlers],
  };
}
