import { describe, expect, it } from "vitest";
import { formatBytes, successRate, usageCsv, usageCoverage, usageJson, type UsageSnapshot, type UsageTotals } from "./usage";
describe("usage presentation", () => {
  it("handles empty history and excludes incomplete calls from success rate", () => {
    expect(successRate({tool_calls:0,incomplete:0,succeeded:0} as UsageTotals)).toBe("—");
    expect(successRate({tool_calls:5,incomplete:1,succeeded:3} as UsageTotals)).toBe("75.0%");
  });
  it("formats binary byte units", () => {
    expect(formatBytes(0)).toBe("0 B"); expect(formatBytes(2048)).toBe("2.0 KiB");
  });
  it("marks pre-collection time as unknown",()=>{
    expect(usageCoverage({since:0,until:100,collected_since:75})).toEqual({partial:true,seconds:25,percent:25});
    expect(usageCoverage({since:100,until:200,collected_since:10})).toEqual({partial:false,seconds:100,percent:100});
  });
  it("exports a versioned report without live call identities or arbitrary extra fields",()=>{
    const report=JSON.parse(usageJson({since:0,until:1,collected_since:0,active:[{id:42,tool:"read_file",workspace:"ws",started_at:0}],active_count:1,secret:"not exported"} as unknown as UsageSnapshot));
    expect(report.schema_version).toBe(1);expect(report.active_count).toBe(1);expect(report.active).toBeUndefined();expect(report.secret).toBeUndefined();
  });
  it("exports only time buckets and measurements", () => {
    const csv=usageCsv({buckets:[{start:0,http_requests:1,tool_calls:2,tokens_in:3,tokens_out:4}]} as UsageSnapshot);
    expect(csv).toContain("estimated_mcp_tokens_in,estimated_mcp_tokens_out");
    expect(csv).toContain("1970-01-01T00:00:00.000Z,1,2,3,4");
  });
});
