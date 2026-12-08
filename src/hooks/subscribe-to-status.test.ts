import { describe, expect, it, vi } from "vitest";
import { subscribeToStatus } from "./subscribe-to-status";

describe("recoverable connection subscription", () => {
  it("retains the live listener after the initial read fails", async () => {
    let emit: (status:string)=>void = () => {};
    const stop = vi.fn();
    const onStatus = vi.fn();
    const onReadError = vi.fn();
    const cleanup = await subscribeToStatus({
      listenStatus: async handler => {emit=handler; return stop;},
      readStatus: async ():Promise<string> => {throw Error("temporary IPC failure");},
      onStatus, onReadError,
    });
    expect(onReadError).toHaveBeenCalledTimes(1);
    expect(stop).not.toHaveBeenCalled();
    emit("online");
    expect(onStatus).toHaveBeenCalledWith("online");
    cleanup();
    expect(stop).toHaveBeenCalledTimes(1);
  });
  it("routes initial snapshots separately and discards them after an event", async () => {
    let emit: (status:string)=>void = () => {};
    const onStatus=vi.fn(), onSnapshot=vi.fn();
    await subscribeToStatus({
      listenStatus: async handler => {emit=handler; return ()=>{};},
      readStatus: async()=>{emit("online");return "old";},
      onStatus,onSnapshot,
    });
    expect(onStatus).toHaveBeenCalledWith("online");
    expect(onSnapshot).not.toHaveBeenCalled();
    await subscribeToStatus({
      listenStatus: async()=>()=>{},
      readStatus: async()=>"initial",
      onStatus,onSnapshot,
    });
    expect(onSnapshot).toHaveBeenCalledWith("initial");
  });
});
