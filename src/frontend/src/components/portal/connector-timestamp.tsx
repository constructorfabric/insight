import { UNMEASURED, connectorTimestamp } from "@/lib/portal/connector-health";

export function ConnectorTimestamp({
  value,
}: {
  value: string | null | undefined;
}) {
  const stamp = connectorTimestamp(value);
  if (!stamp) return <span>{UNMEASURED}</span>;

  return (
    <time dateTime={stamp.iso} title={stamp.iso}>
      <span className="whitespace-nowrap">{stamp.date}</span>
      <span aria-hidden="true" className="hidden sm:inline">
        {" ·"}
      </span>{" "}
      <span className="whitespace-nowrap">{stamp.time}</span>
    </time>
  );
}
