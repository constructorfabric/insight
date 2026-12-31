import type { Meta, StoryObj } from "@storybook/react-vite";
import { TooltipProvider } from "@gears-frontx/ui-kit";

import { compareHistory } from "@/lib/portal/connector-runs";
import { ConnectorRunHistory } from "./connector-run-history";
import {
  asOf,
  finished,
  running,
  starting,
  waiting,
  withdrawn,
} from "./connector-run-history.fixture";
import { ConnectorRunSummary } from "./connector-run-summary";

const meta = {
  title: "Portal/Connector Run History",
  component: ConnectorRunHistory,
  parameters: { layout: "padded" },
  render: (args) => (
    <TooltipProvider>
      <ConnectorRunSummary
        current={args.runs.toSorted(compareHistory)[0]}
        successful={args.runs.find((run) => run.status === "succeeded")}
        asOf={args.asOf}
        className="mb-4"
      />
      <ConnectorRunHistory {...args} />
    </TooltipProvider>
  ),
} satisfies Meta<typeof ConnectorRunHistory>;

export default meta;

export const ConnectionWait: StoryObj<typeof meta> = {
  args: { runs: [waiting, running], syncs: [], limit: 50, asOf },
};

export const StartingHolder: StoryObj<typeof meta> = {
  args: { runs: [waiting, starting], syncs: [], limit: 50, asOf },
};

export const FinishedWithoutStageStart: StoryObj<typeof meta> = {
  args: { runs: [finished], syncs: [], limit: 50, asOf },
};

export const RepeatedWithdrawals: StoryObj<typeof meta> = {
  args: {
    runs: [
      waiting,
      running,
      withdrawn,
      ...Array.from({ length: 15 }, (_, index) => ({
        ...finished,
        sync_id: `finished-${index}`,
        started_at: new Date(Date.UTC(2026, 0, 14, 23 - index)).toISOString(),
      })),
    ],
    syncs: [],
    limit: 50,
    asOf,
  },
};
