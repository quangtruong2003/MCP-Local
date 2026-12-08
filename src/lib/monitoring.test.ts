import { describe,expect,it } from "vitest";
import { duration,isStale,pct,percent,resourceValues,sampleSlots,type ResourceSample } from "./monitoring";
const sample:ResourceSample={ts:100,host_cpu:null,host_ram:4,host_ram_total:8,tree_cpu:2,tree_ram:1,tree_processes:1,tree_read_bps:null,tree_write_bps:8,host_rx_bps:10,host_tx_bps:20,disk_available:null,disk_total:null};
describe("monitoring view models",()=>{
  it("does not present unavailable samples as zero",()=>{
    expect(pct(percent(0,0))).toBe("—");expect(resourceValues(sample,"cpu")).toEqual([null,2]);expect(resourceValues(sample,"io")).toEqual([null,8]);
    expect(resourceValues(sample,"memory")).toEqual([50,12.5]);
  });
  it("keeps gaps and selects the latest sample per slot",()=>{
    const slots=sampleSlots([{...sample,ts:105},sample,{...sample,ts:40},{...sample,ts:130}],60,120,3);
    expect(slots.map(s=>s?.ts??null)).toEqual([null,null,105]);
  });
  it("detects stale or future timestamps",()=>{
    expect(isStale(undefined,100)).toBe(true);expect(isStale(50,100)).toBe(true);expect(isStale(107,100)).toBe(true);expect(isStale(90,100)).toBe(false);
    expect(duration(3660)).toBe("1h 1m");
  });
});
