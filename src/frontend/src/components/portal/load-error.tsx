import { ComingSoon } from "@/components/widgets/coming-soon";

export function LoadError({ onRetry }: { onRetry: () => void }) {
  return (
    <div className="mx-auto w-full max-w-md p-8">
      <ComingSoon variant="card" state="error" onRetry={onRetry} />
    </div>
  );
}
