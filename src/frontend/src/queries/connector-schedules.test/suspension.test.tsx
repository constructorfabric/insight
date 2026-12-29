import { instance, read, setup, summary } from "./fixtures";
import { onlineManager } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";

import * as api from "@/api/connector-health-client";
import { ConnectorsApiError } from "@/api/connectors-client";
import {
  useConnectorHealth,
  useConnectorSchedule,
  useConnectorScheduleSuspension,
  useWriteConnectorSchedule,
} from "../connector-health";

const etag = '"suspend-initial"';

function observed(suspended: boolean, suspensionEtag: string) {
  return {
    ...read,
    schedule: {
      ...read.schedule,
      status: suspended ? ("paused" as const) : ("inherited" as const),
      live: {
        crons: ["0 4 * * *"],
        suspended,
        suspension_etag: suspensionEtag,
        observed_at: "2026-01-15T12:02:00Z",
      },
    },
  };
}

async function mount() {
  const options = setup();
  const pane = () =>
    renderHook(
      () => ({
        detail: useConnectorSchedule(instance, false),
        suspension: useConnectorScheduleSuspension(instance),
        write: useWriteConnectorSchedule(instance),
      }),
      options
    );
  const initial = observed(false, etag);
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(initial);
  vi.mocked(api.getConnectorHealth).mockResolvedValue({
    ...summary,
    connectors: [
      {
        ...instance,
        configured: true,
        title: "Example Tracker",
        schedule: initial.schedule.live,
      },
    ],
  });
  const summaryHook = renderHook(() => useConnectorHealth(), options);
  const hook = pane();
  await waitFor(() => {
    expect(summaryHook.result.current.data?.connectors[0].schedule).toEqual(
      initial.schedule.live
    );
    expect(hook.result.current.detail.isSuccess).toBe(true);
  });
  return { pane, hook, summaryHook };
}

it("keeps the remounted panel pending and ignores an older Pause response", async () => {
  const { pane, hook, summaryHook } = await mount();
  let reply!: (read: api.ScheduleRead) => void;
  vi.mocked(api.putConnectorScheduleSuspension).mockImplementation(
    () =>
      new Promise((resolve) => {
        reply = resolve;
      })
  );
  act(() => hook.result.current.suspension.mutate({ etag, suspended: true }));
  await waitFor(() =>
    expect(api.putConnectorScheduleSuspension).toHaveBeenCalled()
  );
  hook.unmount();

  const resumed = observed(false, '"suspend-resumed"');
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(resumed);
  const reopened = pane();
  await waitFor(() => {
    expect(reopened.result.current.suspension.isPending).toBe(true);
    expect(reopened.result.current.detail.data).toEqual(resumed);
  });
  const stillReading = Promise.withResolvers<api.ScheduleRead>();
  const confirming = vi.fn(() => stillReading.promise);
  vi.mocked(api.getConnectorSchedule).mockImplementationOnce(confirming);
  await act(async () => reply(observed(true, '"suspend-paused"')));
  await waitFor(() => expect(confirming).toHaveBeenCalled());
  await act(async () => {
    await reopened.result.current.detail.refetch();
  });
  expect(reopened.result.current.detail.data).toEqual(resumed);
  expect(
    summaryHook.result.current.data?.connectors[0].schedule?.suspended
  ).toBe(false);
  const olderObservation = observed(true, '"suspend-paused"');
  olderObservation.schedule.live.observed_at = summary.as_of;
  await act(async () => stillReading.resolve(olderObservation));
  await waitFor(() =>
    expect(reopened.result.current.suspension.isPending).toBe(false)
  );
  expect(reopened.result.current.detail.data).toEqual(resumed);
});

it("clears a lost Pause acknowledgement when the read confirms it and updates the list", async () => {
  const { hook, summaryHook } = await mount();
  vi.mocked(api.putConnectorScheduleSuspension).mockRejectedValue(
    new ConnectorsApiError(503, null)
  );
  const paused = observed(true, '"suspend-paused"');
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(paused);

  await act(async () => {
    await hook.result.current.suspension.mutateAsync({ etag, suspended: true });
  });
  await waitFor(() => {
    expect(hook.result.current.suspension.isError).toBe(false);
    expect(hook.result.current.detail.data).toEqual(paused);
    expect(
      summaryHook.result.current.data?.connectors[0].schedule?.suspended
    ).toBe(true);
  });
});

it("keeps a conflict visible after refreshing to another admin's state", async () => {
  const { hook, summaryHook } = await mount();
  const conflict = new ConnectorsApiError(412, null);
  vi.mocked(api.putConnectorScheduleSuspension).mockRejectedValue(conflict);
  const active = observed(false, '"suspend-resumed"');
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(active);

  await act(async () => {
    await expect(
      hook.result.current.suspension.mutateAsync({ etag, suspended: true })
    ).rejects.toBe(conflict);
  });
  await waitFor(() => {
    expect(hook.result.current.suspension.error).toBe(conflict);
    expect(hook.result.current.detail.data).toEqual(active);
    expect(
      summaryHook.result.current.data?.connectors[0].schedule?.suspended
    ).toBe(false);
  });
});

it("keeps a confirmed pause when a concurrent schedule save returns an older observation", async () => {
  const { hook, summaryHook } = await mount();
  const writeReply = Promise.withResolvers<api.ScheduleRead>();
  vi.mocked(api.putConnectorSchedule).mockReturnValue(writeReply.promise);
  act(() =>
    hook.result.current.write.mutate({ etag: read.etag, crons: ["0 4 * * *"] })
  );
  await waitFor(() => expect(api.putConnectorSchedule).toHaveBeenCalled());

  const saved = { ...observed(false, etag), etag: '"2"' };
  saved.schedule.revision = 2;
  saved.schedule.live.observed_at = "2026-01-15T12:02:00.123001Z";
  const paused = { ...observed(true, '"suspend-paused"'), etag: '"2"' };
  paused.schedule.revision = 2;
  paused.schedule.live.observed_at = "2026-01-15T12:02:00.123999Z";
  vi.mocked(api.putConnectorScheduleSuspension).mockResolvedValue(paused);
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(paused);
  await act(async () => {
    await hook.result.current.suspension.mutateAsync({ etag, suspended: true });
  });

  const readReply = Promise.withResolvers<api.ScheduleRead>();
  const readAfterSave = vi.fn(() => readReply.promise);
  vi.mocked(api.getConnectorSchedule).mockImplementationOnce(readAfterSave);
  try {
    await act(async () => writeReply.resolve(saved));
    await waitFor(() => expect(readAfterSave).toHaveBeenCalled());
    expect(hook.result.current.detail.data).toEqual(paused);
    expect(
      summaryHook.result.current.data?.connectors[0].schedule?.suspended
    ).toBe(true);
  } finally {
    await act(async () => readReply.resolve(paused));
  }
});

it("surfaces 412 even if the replacement workflow is already paused", async () => {
  const { hook } = await mount();
  const conflict = new ConnectorsApiError(412, null);
  const replacement = observed(true, '"suspend-replacement"');
  vi.mocked(api.putConnectorScheduleSuspension).mockRejectedValue(conflict);
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(replacement);

  await act(async () => {
    await expect(
      hook.result.current.suspension.mutateAsync({ etag, suspended: true })
    ).rejects.toBe(conflict);
  });
  await waitFor(() =>
    expect(hook.result.current.detail.data).toEqual(replacement)
  );
});

it("refreshes the detail if its first read after a successful Pause fails", async () => {
  const { hook, summaryHook } = await mount();
  const paused = observed(true, '"suspend-paused"');
  vi.mocked(api.putConnectorScheduleSuspension).mockResolvedValue(paused);
  vi.mocked(api.getConnectorSchedule)
    .mockRejectedValueOnce(new Error("temporary detail network outage"))
    .mockResolvedValue(paused);

  await act(async () => {
    await hook.result.current.suspension.mutateAsync({ etag, suspended: true });
  });
  await waitFor(() => {
    expect(hook.result.current.detail.data).toEqual(paused);
    expect(
      summaryHook.result.current.data?.connectors[0].schedule?.suspended
    ).toBe(true);
  });
});

it("marks the detail unknown if both reads fail and keeps checking after recovery", async () => {
  const { hook } = await mount();
  const paused = observed(true, '"suspend-paused"');
  vi.mocked(api.putConnectorScheduleSuspension).mockResolvedValue(paused);
  vi.mocked(api.getConnectorSchedule).mockRejectedValue(
    new Error("detail unavailable")
  );
  vi.mocked(api.getConnectorHealth).mockRejectedValue(
    new Error("summary unavailable")
  );

  await act(async () => {
    await expect(
      hook.result.current.suspension.mutateAsync({ etag, suspended: true })
    ).rejects.toThrow();
  });
  await waitFor(() => expect(hook.result.current.detail.isError).toBe(true));
  vi.mocked(api.getConnectorSchedule).mockResolvedValue(paused);
  await act(async () => {
    await hook.result.current.detail.refetch();
  });
  await waitFor(() => expect(hook.result.current.detail.data).toEqual(paused));
});

it("does not accept the cached detail when the browser goes offline during confirmation", async () => {
  const { hook } = await mount();
  const paused = observed(true, '"suspend-paused"');
  vi.mocked(api.putConnectorScheduleSuspension).mockResolvedValue(paused);
  vi.mocked(api.getConnectorSchedule)
    .mockImplementationOnce(async () => {
      onlineManager.setOnline(false);
      throw new Error("offline during readback");
    })
    .mockResolvedValue(paused);
  try {
    await act(async () => {
      await expect(
        hook.result.current.suspension.mutateAsync({ etag, suspended: true })
      ).rejects.toThrow("Could not read back schedule suspension");
    });
    expect(hook.result.current.detail.data?.schedule.live?.suspended).toBe(
      false
    );
  } finally {
    await act(async () => onlineManager.setOnline(true));
  }
  await waitFor(() => expect(hook.result.current.detail.data).toEqual(paused));
});

it("uses the stored acknowledgement while the cluster change is pending", async () => {
  const { hook } = await mount();
  const saved: api.ScheduleRead = observed(false, etag);
  saved.schedule.suspension = {
    manual: true,
    etag: '"suspend-saved"',
    pending: true,
  };
  vi.mocked(api.putConnectorScheduleSuspension).mockResolvedValue(saved);
  vi.mocked(api.getConnectorSchedule).mockClear();
  act(() => hook.result.current.suspension.mutate({ etag, suspended: true }));
  await waitFor(() =>
    expect(hook.result.current.suspension.isSuccess).toBe(true)
  );
  expect(hook.result.current.detail.data?.schedule.suspension).toEqual(
    saved.schedule.suspension
  );
  expect(hook.result.current.detail.data?.schedule.live?.suspended).toBe(false);
  expect(api.getConnectorSchedule).not.toHaveBeenCalled();
});
