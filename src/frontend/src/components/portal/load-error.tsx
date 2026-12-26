import { ComingSoon } from "@/components/widgets/coming-soon";

export function LoadError({
  onRetry,
  label,
}: {
  onRetry: () => void;
  label?: string;
}) {
  return (
    <div className="mx-auto w-full max-w-md p-8">
      <ComingSoon variant="card" state="error" label={label} onRetry={onRetry} />
    </div>
  );
}
