import type { Meta, StoryObj } from "@storybook/react-vite";
import { TooltipProvider } from "@gears-frontx/ui-kit";

import { ConnectorRunHistory } from "./connector-run-history";
import { asOf, running, waiting } from "./connector-run-history.fixture";
import { ConnectorRunSummary } from "./connector-run-summary";

const meta = {
  title: "Portal/Connector Run History",
  component: ConnectorRunHistory,
  parameters: { layout: "padded" },
  render: (args) => (
    <TooltipProvider>
      <ConnectorRunSummary
        current={running}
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
