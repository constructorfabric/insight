import { DialogHeader, DialogTitle } from "@gears-frontx/ui-kit";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";

export function DialogRead({
  title,
  failed,
  onRetry,
}: {
  title: string;
  failed: boolean;
  onRetry: () => void;
}) {
  return (
    <>
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
      </DialogHeader>
      {failed ? (
        <div>
          <ComingSoon variant="card" state="error" onRetry={onRetry} />
        </div>
      ) : (
        <CenteredSpinner className="min-h-40" />
      )}
    </>
  );
}
