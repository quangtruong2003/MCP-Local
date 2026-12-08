# Local MCP usage analytics

## Measurement contract

The Dashboard reports measurements since the first launch of the new collector.
Historical diagnostics are deliberately not imported: they do not contain reliable
payload lengths or tool outcomes.

- **HTTP requests:** completed HTTP exchanges at the local /mcp router (response
  headers returned). Includes initialization, discovery and other protocol traffic;
  not equivalent to tool executions. HTTP status >=400 is an HTTP error.
- **Tool calls:** ended invocations reaching WorkspaceServer.call_tool, with
  success, protocol/tool error, policy block, timeout, dropped future (cancelled),
  or incomplete response. Unknown tools are grouped under a fixed label.
  The latency is server execution duration plus measurement overhead, not remote
  model latency or the full HTTP streaming duration.
- **In / Out:** direction from the local MCP server's perspective. The measured
  payload is re-serialized tool parameters and result/error (not HTTP framing,
  compressed wire bytes, whole conversation context, model billing, cached,
  reasoning or actual image tokens). For payloads up to 64 KiB the collector
  counts ordinary o200k_base tokens. Above that limit it uses ceil(bytes/4)
  and increments a fallback counter. Serialized images/base64 are included as
  payload text and are not a measure of model image tokens.
- **Active calls:** current process only, with a peak since launch. The snapshot
  lists at most 100 active calls but reports the full count. The time filter
  applies to ended requests, not the live list.
- **Ranges:** rolling 1h, 24h, 7d, 30d, completed-event time. The chart has 24
  time buckets; timestamps are UTC internally and displayed in local time.
  Percentiles use nearest rank, over ended tool calls in the chosen window.
  Incomplete responses are excluded from the success-rate denominator.
- **Workspace:** only IDs of real approved workspaces are persisted, never paths
  or arguments. The UI resolves display names using the existing local list.

## Storage and overhead

An independent SQLite database (`mcp_usage.sqlite3` in the Tauri application
data directory) stores only timestamps, known tool labels, validated workspace
IDs, outcome categories, duration, byte counts, token counts and fallback flags.
No raw prompts, file contents, response contents, tokens/credentials, endpoint
URLs, or actual protocol session IDs are persisted by analytics. Serialization copies at most
64 KiB per direction into a transient buffer for tokenization. SQLite and
tokenization run on one bounded worker; the MCP path uses non-blocking queue
submission. No network telemetry is sent. The Dashboard explicitly shows lost
measurements since process start if the queue or storage fails.

Retention is 30 days and approximately 200,000 events, pruned every minute
when the collector is active. The UI warns if the row cap truncated history.
The worker commits small batches using WAL; a crash or abrupt process termination
may lose measurements still in memory. Usage queries are desktop-only Tauri IPC,
not exported as MCP tools. Polling runs only while its Analytics section is mounted
and visible. Usage refreshes every 3s (1h), 5s (24h), or 15s (7d/30d);
monitoring refreshes every 15s. Both share one range selector. Requests
are single-flight within each mounted view, ignore stale replies, and
back off after transient errors. No change to connection identity, tool schema, access policy,
or audit guarantees is required.

## Verification

```powershell
npm test
npm run verify:frontend-ux
cargo test -p mcp-usage --locked -j 2 --config profile.dev.opt-level=0 --config profile.dev.debug=0
cargo check -p local-workspace-mcp-manager --lib --locked -j 2
cargo test -p local-workspace-mcp-manager --test mcp_integration usage_measures_real_stateless_mcp_traffic --locked -j 2
```

The browser smoke test uses synthetic IPC fixtures, not the live MCP endpoint.
Build/test a new binary before replacing the running manager. No telemetry from
the old binary is available through the new command until the updated app runs.

## System and activity monitoring

The dashboard has three additional views (System resources, Connection health,
Session timeline), each with rolling 1h / 24h / 7d / 30d history. UI refreshes
every 15 seconds while visible; first-page session details refresh every 10s.

**System resources.** A dedicated usage worker samples via sysinfo about every
15 seconds, including while the UI is hidden. Host CPU and RAM; manager and
observed descendant CPU (normalized across logical cores), summed resident RAM
and process count; observed process read/write I/O rates; summed host-interface
receive/transmit rates; and the application-data volume capacity/free space.
The first CPU/rate sample and intervals longer than 45 seconds are unavailable,
not zero. Counter resets and newly discovered processes/interfaces do not
produce artificial spikes. Short-lived/reparented processes and WSL-internal
processes can be missed; process RSS can double-count shared pages, OS I/O
accounting may include non-disk operations, and host interface sums may include
virtual adapters and double-count traffic. Charts show the latest retained sample
in each of 60 intervals rather than falsely interpolating missing values.

**Connection health.** Records manager state transitions and a 15-second
heartbeat independently from request traffic. Time between observations
is credited only if both belong to the same application run and the gap
is at most 45 seconds. Offline application/suspend periods are unknown.
Observed online share = online seconds / observed seconds, not SLA uptime.
Coverage = observed seconds / selected time range. A direct, single-attempt
HTTPS probe uses the existing online manager endpoint every 60 seconds, with
3-second timeout, no redirects, no retries, and no state mutation.
The status must be 204 with the bridge marker. Probe results arriving after
endpoint rotation are discarded. Displays sample coverage, state change log,
probe success ratio, recent probe outcomes and latency. Probe success is
measured only from this machine and only while the manager reports online.

**Session timeline.** The current MCP server is stateless; these are inferred
workspace activity groups, not ChatGPT conversation IDs. An opaque random UUID
is assigned when the first tool begins. Concurrent tool calls for the same
approved workspace share a group; the group ends on app restart or after
15 minutes without running calls. Calls lacking workspace attribution share a
general-activity group. Migration adds nullable session columns without
rewriting historical records; old calls are not retroactively grouped.
The UI shows up to 50 recent matching groups, active groups first, and
pages of 50 completed events with active calls on the latest page. Matching
groups include their full retained totals, even if some calls predate the range.

All monitoring tables use the existing local SQLite database, the same bounded
queue, and a 30-day / approximately 200,000-row retention cap per table.
Only numeric measurements, fixed status/outcome tags and opaque IDs are saved.
No hostnames, endpoint URLs, process names, commands, interface names or
request contents are persisted by the new monitoring code. No external analytics
service is used. The HTTPS probe is limited to the existing tunnel health route.
The new commands `monitor_snapshot` and `session_detail` are desktop-only IPC.
No installer or application executable is generated by the source checks below.

```powershell
npm test
npm run verify:frontend-ux
cargo check -p mcp-usage --tests --locked -j 2
cargo check -p local-workspace-mcp-manager --lib --locked -j 2
```


## Protocol diagnostics and safe sharing

The Settings → Diagnostics view shows recent protocol events, registry size,
schema drift, handler count, and lost diagnostic log events. Search, issue-only
filter, clipboard and JSON export work on local report data. Shareable exports
omit the hostname, local port and free-form sidecar logs. Review them before
sharing: they still include timestamps, known tool names and protocol metadata.

The registration fingerprint and discovery response now use the same sorted
public tool list including the screenshot resource metadata. Previously these
lists could differ, falsely reporting schema drift. Diagnostics logs use a
bounded 512-event queue and one writer; sequence assignment and enqueue happen
under the same short lock. Client-supplied unknown tool names, unexpected
request paths/methods and malformed protocol versions are replaced with fixed
labels. Log failures/dropped events are counted. Security audit storage is
unchanged and remains independent.

New logs use `mcp_diagnostics.v2.jsonl` plus one rotated backup, approximately
4 MiB each; the previous `mcp_diagnostics.jsonl` is left untouched. Abrupt exits
may lose queued diagnostic entries. The capability URL is masked by default in
the UI; explicit reveal/copy still works. Pause denies new calls, not necessarily
already-running calls. Command execution is not a filesystem sandbox.

## Verification of product evolution

The isolated browser harness uses delayed mock IPC to assert at most one
in-flight usage query per mounted view during rapid time-range changes,
latest-range response selection, and error recovery. It also checks endpoint
mask/reveal, analytics navigation, session details and diagnostic issue filtering
at four viewport sizes. Rust diagnostics regressions cover ordered concurrent
log events and redaction (compile checks do not execute these tests).


## Public ingress resilience and access-state consistency

The Go Funnel bridge admits at most 16 simultaneous authorized MCP HTTP
exchanges per sidecar, including streaming response bodies. Extra exchanges
receive HTTP 429 with Retry-After: 2; no automatic request replay occurs.
The capability-protected health route is independent of MCP slots. Unknown
capabilities and traversal-like paths return 404. The bridge strips untrusted
forwarding headers, rewrites the upstream path without the capability, and
does not use environment proxies for the loopback hop. Generic upstream
errors return HTTP 502 without exposing arbitrary transport error text.
Header reads are bounded to 15s, idle connections to 90s, and headers to
64 KiB (plus Go's internal parsing allowance). Active streams are not subject
to a new total-duration timeout. These limits protect the public bridge,
not direct loopback access or processes that continue after a client disconnect.
HTTP 429 responses at the sidecar do not reach the Rust analytics collector;
the Dashboard HTTP counts remain local MCP exchanges, not edge traffic.

The core PauseFlag is shared with the connection manager, so all status
snapshots and emitted state reflect the actual policy. Desktop/tray
pause/resume operations are serialized; pause is published before browser
cleanup. Dashboard Pause is immediate and does not wait for connection
start/stop UI controls. Already-running non-browser tools may finish;
the browser service separately stops its runtime when paused. No new
privilege is granted, and full-access enablement still requires typed
confirmation. Quick navigation (Ctrl/Cmd+K or the search button) only
navigates pages, never mutates settings.

Verification: isolated Go bridge tests cover streaming slot saturation,
health availability, release, large responses, header stripping, traversal
and empty capability denial. Browser IPC fixtures simulate pause/resume
and keyboard navigation; Tauri Rust tests compile with cargo check --tests.
Full sidecar test execution and Rust core runtime tests require a successful
local toolchain/dependency build.


## Rate protection, session-query optimization and report export

The public bridge also applies a single token bucket per sidecar: refill
10 admitted MCP exchanges per second, initial/maximum burst 40. Saturation
returns HTTP 429 with Retry-After: 1 for rate exhaustion (2 for concurrency
exhaustion). Invalid capability paths and health checks do not consume tokens.
This is an application-specific default, not an empirically tuned production
limit. No IP tracking, replay, or new dependency is introduced. Edge rejections
remain outside the Rust HTTP analytics collector.

The usage worker schedules retention maintenance on a monotonic timer even
when no user is issuing requests. Already-abandoned query jobs are skipped
before executing their SQL. Session summaries select the newest bounded
groups first and calculate full retained totals only for selected groups,
including active groups with retained activity outside the requested range.
Future-timestamp rows are excluded from summary calculations. The benchmark
`node scripts/benchmark-session-query.mjs` compares the actual production SQL
with its predecessor in an isolated in-memory database of 200,000 synthetic
rows, checking identical results on the generated workload at all four ranges.
On the development PC, median times (seven iterations) were 1.02→0.96 ms
(1h), 11.48→6.62 ms (24h), 106.04→42.15 ms (7d), 302.05→119.72 ms (30d).
These measurements are query-only, not end-to-end app latency.

Usage marks wholly pre-collection buckets as unknown, flags partial ranges,
and adds a versioned JSON export alongside the bucket CSV. JSON includes
retained totals, buckets, breakdowns, recent events and measurement limits;
it omits the live-call list. Known tool labels, workspace IDs, and timestamps
remain in the export: review before sharing. Collection start does not prove
continuous app uptime or absence of dropped events.

## Command runner reliability

Command runner creates a Windows Job Object before starting a child, rejects
failed assignment instead of falling back to uncontained execution, and closes
the job before waiting on stdout/stderr drains even after normal parent exit.
This prevents attached descendants retaining inherited pipes from extending
the wait indefinitely. Job configuration failures now release the handle.
PowerShell only tries the fallback executable on a missing-executable error,
not on failures after launch. The small interval between spawn and job
assignment remains; this is not a filesystem sandbox and not a full
cancellation mechanism. Background descendants are not intended to survive
normal command completion. A regression test exercises inherited pipes.


## Workspace permission profiles

Five fixed profiles map to the existing capability columns; no new database
schema or MCP tool is needed. The desktop IPC defaults to Read only when a
profile is omitted. Workspaces selects a profile before adding a root and
allows atomically updating all capability columns on an existing root.
Onboarding adds read-only roots. Full computer access remains an explicit,
separate confirmed action; missing drives are registered with full stored
permissions as before. Global unrestricted mode overrides the stored
capabilities, and profile edits are rejected while it is active.
No existing workspace is migrated or automatically modified.

Workspace insertion and its permanent session grant share a transaction;
a failed grant rolls back the registration. Profile changes use a single
UPDATE, preventing an intermediate combination of permissions. UI audit
entries record the selected profile using the existing best-effort admin audit.
Profiles do not cancel running operations or prevent access through another
overlapping approved root; executable permissions are not a Windows sandbox.
The frontend identifies custom combinations rather than mislabeling them.


## Audit history and startup loading

Activity now separates the live feed (latest 100 events) from historical
queries over the complete retained append-only audit database. History has
50 rows per page, with a next/previous cursor and an explicit refresh to
start a newer snapshot. The upper event ID is preserved when moving through
pages; concurrent append-only records do not shift older pages. Current
workspace names are joined at query time, so changing/removing a workspace
can affect name-based searches. No total count scan or background polling
is required. Search accepts at most 8 literal whitespace-separated terms
and a 1024-byte backend limit (256 characters in the UI); SQLite's ASCII
case folding applies. It searches metadata, not detail JSON. Audit paths
and workspace identifiers remain local sensitive metadata.

A desktop-only IPC command reads through a separate read-only WAL connection
on a blocking worker, rather than holding the shared audit writer mutex.
The additive decision/id index supports filtered pagination; creating the
index on an existing large database may add startup work and disk space.
The append-only triggers, original recording path and audit retention are
unchanged. Unindexed substring search can still scan many rows; the
2-second busy timeout is not a query execution deadline. Long readers can
delay WAL checkpointing.

The cursor uses one tight upper rowid bound (min(snapshot ID, cursor - 1)).
On 200,000 synthetic rows, the reproducible script
`node scripts/benchmark-audit-history.mjs` compared a hypothetical OFFSET
implementation against keyset pagination for identical 50-row results:
all decisions, offset 180,000: 2.715 vs 0.059 ms median;
blocked decisions, offset 40,000: 2.897 vs 0.090 ms median.
This is an in-memory SQL microbenchmark, not live app latency. The original
UI did not provide historical pagination.

Secondary routes Activity, Workspaces and Settings are now dynamically
imported with a Suspense loading state; Dashboard remains eager. The
isolated production frontend bundle entry decreased from 500.96 kB
(147.18 kB gzip) before splitting to 387.22 kB (118.60 kB gzip).
Combined JS chunks total approximately 504.47 kB uncompressed; only the
initial load is smaller, not the installed bundle. Browser smoke tests
cover page navigation and audit-history pagination, search and retry.
Core runtime tests exercise snapshot stability, literal search and an
independent WAL reader while a writer commits.


## Settings consistency and portable preferences

Desktop settings IPC now takes an explicit typed patch rather than the
entire cached AppSettings object. The controller loads and merges under the
same lock used by MCP privacy changes; unknown patch fields are rejected.
Desktop mutations are serialized through runtime synchronization. The UI
queues mutations, refreshes on visibility and successful Agent audit
events, and ignores stale reads. Theme and general switches reflect saved
state, rather than presenting an uncommitted selection as durable.

MCP settings changes keep the lock through audit and rollback. The runtime
Agent policy is published only after successful audit. If rollback fails,
the restrictive persisted capture policy is retained and an error returned.
The desktop read uses the controller lock. OS startup registration is
changed only when its preference changes, before settings persistence;
a failed file write attempts to restore the previous registration.
Unrestricted revocation is synchronized before waiting for browser cleanup.
File persistence and the OS registry are not a single crash-atomic
transaction; OS rollback is best effort. This does not change MCP's
non-escalation policy or existing desktop confirmation requirements.

Settings > General > Preferences backup exports a versioned JSON file
containing exactly theme, close_to_tray, start_minimized_to_tray, agent_mode
and visual_verification. Import validates version, exact keys, types and a
16 KiB limit, then previews all five changes and requires an explicit restore.
Credentials, connection identity, hostname, workspace roots/permissions,
capture permission/scope, unrestricted/browser access and startup
registration are excluded. It is not a full database or workspace backup.
No permission or connection state is changed by exporting/importing this
format. The user still controls whether to save and restore it.

Run `node scripts/verify-settings-controller.mjs` to execute the production
settings module tests in an isolated Cargo harness without linking the
Tauri/WebView application. It uses offline cached dependencies, a copy of
the workspace lockfile and temporary test settings. 21 tests passed,
including stale privacy changes, precommit failure, audit rollback and
concurrent desktop mutation during rollback. The full Tauri settings test
attempt timed out compiling dependencies; `cargo check --tests` succeeded.
The browser harness verifies JSON download, import with preview, rejection
of privilege fields, failed save/retry and explicit field patches.


## Managed command cancellation and execution admission

Dashboard > Active commands lists the command and PowerShell executions
owned by this manager, independently of the usage recorder. It shows a
local task ID, workspace, elapsed time and running/cancelling/finishing
state. It polls every 3 seconds only while the dashboard is visible;
refresh is explicit and errors retain the last received state. The
desktop-only cancellation command accepts an opaque manager task ID,
never a PID, executable path or caller-specified process. Confirmation
warns that file edits and external side effects are not rolled back.

The shared per-manager task registry admits at most four authorized
executions at a time (including cleanup). Extra commands return
EXECUTION_BUSY, without automatic replay. This is a conservative
application default independent of the public Funnel HTTP limits, not a
measured throughput optimum. Both command handlers use Tokio blocking
workers, so long-running child supervision no longer occupies an async
runtime worker directly. Admission and cancellation do not depend on
analytics being enabled. Cancel requests are idempotent; a command that
has already exited can finish normally despite a racing cancel request.
The runner observes cancellation on its existing 10 ms poll, closes the
owned Windows Job Object and reaps the child before draining output.
Cancellation is returned as COMMAND_CANCELLED (no partial stdout/stderr
in that error). The UI acknowledges only a request, not completed
termination. Normal timeout results retain their existing output schema.

This does not cancel browser calls, file operations, unmanaged programs
or every possible external side effect. A disconnected client can leave
a blocking worker running until completion, timeout or desktop cancel.
The spawn/Job assignment interval and descendants outside that job remain
limitations. Pause continues to block new calls; cancel active managed
commands separately. Audit records the desktop cancellation request and
the MCP error when the runner observes cancellation. Usage classifies
nonzero exit status as failed, timed-out output as timeout, capacity
rejection as blocked and cancellation as failed; old data is not rewritten.
The security audit decision still describes the authorization/execution
pipeline, not necessarily the child process exit status.

Run `node scripts/verify-execution-runner.mjs` for a Windows-only isolated
harness that directly compiles the production runner, resolver, policy,
registry and Job Object module, without linking the Tauri application.
51 tests passed, including a real child/grandchild cancellation, no
survivor marker after cancellation, inherited pipes on normal parent exit,
timeout, bounded output, cancellation before spawn, slot reuse and outcome
classification. The frontend browser harness uses mock IPC and verifies
confirmation, retry, task isolation and all four viewport sizes.


## Command admission, matching requests and recent runner results

The command and PowerShell handlers now reserve an owned permit before
submitting a blocking worker. At most four permits can be outstanding
per manager, including work awaiting its blocking thread, authorization,
execution, cleanup and result construction. The permit belongs to the
worker rather than the request future, so a dropped caller cannot free
a slot while the worker is still running. Overload returns EXECUTION_BUSY
through the existing capability/audit pipeline; the rejection itself
still performs a synchronous database authorization/audit operation.
The existing task registry remains a separate bound on registered jobs.

The desktop Active commands panel shows admitted workers, capacity
warnings, and the count of other active requests with a matching
fingerprint. A process-keyed in-memory hash covers the typed request
arguments, script or program, cwd, timeout and effective unrestricted
policy; matches are scoped to the same tool kind and workspace ID.
No fingerprint or request payload is returned in the registry snapshot
or stored in its recent history. This is an advisory exact-parameter
match, not semantic duplicate detection or an idempotency key. Legitimate
matching requests continue to execute; no automatic cancellation,
replay, or suppression is performed. Hash collisions are possible.
Other tools and earlier completed requests are not matched.

Recent command results keeps the last 20 registered runner outcomes
in memory, newest first, with task ID, kind, workspace and elapsed time.
It resets at process restart, does not include rejected/unregistered
requests, and does not store command output or arguments. A runner result
is not a guarantee of successful MCP delivery or a durable audit entry.
After a cancel request the UI can show the final observed result; if
the task disappears without retained history, the outcome is explicitly
unknown. Explicit COMMAND_CANCELLED now counts as cancelled (rather
than failed) in usage analytics; dropped request futures also contribute
to the existing cancelled metric. Historical analytics are not rewritten.

Command and PowerShell authorization use the same unrestricted policy
snapshot as the workspace capability check. This eliminates the mixed
snapshot race, not the broader in-flight revocation limitation.
Successful operation-specific audit metadata retains the unrestricted
marker whenever the authorization snapshot was unrestricted.
The existing permission and Pause semantics for admitted operations
are preserved.

Verification: Windows runner harness 56/56, Core 117/117, frontend
39/39, Tauri cargo check --tests, isolated frontend build and four
viewport tests passed. The 32-thread contention test holds all successful
reservations until every thread attempts admission and verifies exactly
four permits. A real PowerShell script is cancelled before its second
file write. The browser uses mock IPC for the admission, matching
requests, cancellation completion and history views. Main JS entry
391.52 to 393.69 kB; gzip 119.65 to 120.22 kB. No installed-app cold start,
full Tauri runtime or end-to-end public load benchmark was performed.
