# Hybrid Windows Computer Use

This is the application's own MCP integration, not the ChatGPT built-in Computer Use tool. No new OpenAI API credentials are required. It is intentionally window-scoped, off by default, in-memory and separate from Full Access. It is **not an OS sandbox**: existing unrestricted execution privileges still apply to other tools, and Windows global input can race with concurrent local input or application focus changes. Use an isolated, non-sensitive test window; do not share the capability URL. Anyone authorized to call this MCP endpoint can use the active approved session. There is no per-chat identity binding.

## Start and stop

1. Install a build containing these changes; refresh the connector tools in ChatGPT.
2. Connect MCP, resume access and enable Screen capture locally in Settings → Agent.
3. In Settings → Computer Use, turn on the single Computer Use switch. This is standing permission for eligible application windows on any connected display; no per-window confirmation is needed. It is initially off and not restored automatically on restart or reconnect.
4. The agent can use list_capture_targets then computer_focus with target_id for a window, or computer_observe for the current foreground window. Windows may still require manual foreground activation. Every input remains bound to a fresh window-specific observation. Internal target sessions expire after five minutes or 100 actions and a subsequent observe creates a new target session while standing permission remains on.
5. Turn off the switch, use Stop Computer Use in the tray, or use global Pause. Disconnect, capability rotation, screen-capture revocation and exit also revoke standing permission. An already submitted action may finish. computer_end_session clears only the current target session, not the standing permission.

Whole displays remain observable through the separate capture tools when display capture is authorized; arbitrary desktop-global input, secure desktop, password entry, and input outside eligible windows are not supported. The local switch is the only way to grant the standing permission; MCP cannot enable it.

## MCP contract

- `computer_session_status`: non-sensitive readiness, remaining time, action count, busy and fresh observation flags. No session ID, title or preview is exposed by this status tool.
- `computer_find_elements`: filter the current unused observation by optional element ID, name substring, role or supported pattern. It is a snapshot lookup, not a live read.
- `computer_wait_for_element`: bounded fresh observations until a visible element matches name, role or pattern. Requires the current session ID. Soft 500–8000 ms timeout and at most four captures; capture/provider time can exceed the requested timeout. No input or automatic retry of actions.
- `computer_end_session`: revoke only the matching session ID; cannot start or renew a session.

- `computer_focus`: with standing permission, accepts a target_id for an eligible window returned by list_capture_targets; legacy mode accepts only the approved window. Windows may deny foreground activation, in which case the user must activate it manually.
- `computer_observe`: foreground window PNG (max edge 1280 px, max PNG 3 MiB) and JSON observation including session ID, single-use frame ID, geometry, image dimensions, keyboard readiness, bounded UIA control tree and element IDs. UIA returns at most 80 nodes, depth 8, a soft two-second traversal budget and per-COM-transaction timeouts. UIA can be partial, especially for multi-process/custom UI. No Value/Text pattern is read; password/foreign-process node names and descendants are suppressed.
- `computer_action`: session_id, observation_id, action. Input is one bounded batch, followed by a best-effort fresh observation; never retry automatically after submission. An observation lasts 60 seconds and is consumed before input. If the post-action observation fails, the receipt still indicates submission; observe again. Submission does not establish application outcome.

Action kinds: focus, move, click (left/right/middle), double_click, drag, scroll (signed vertical/horizontal wheel notches), type (1–128 UTF-16 code units, no controls), keypress (navigation keys and Ctrl+A/F/Z/Y/S only), click_element. Image coordinates are relative to the returned PNG. UIA element click re-resolves a unique visible, enabled matching element with a stable Runtime ID and uses its verified center. Additional semantic actions: `invoke_element`, `set_value` (0–1024 UTF-16 units), `set_checked`, `select_element`, and `set_expanded`. These use real Invoke, Value, Toggle, SelectionItem and ExpandCollapse patterns when advertised in the observation. Checkbox, selection and expansion actions check current state and return `already_satisfied:true` without submitting a redundant provider call. The observation includes supported patterns and available checked/selected/expanded states, but never reads textbox values. Semantic actions recheck Runtime ID, geometry, visibility, password state, process, foreground and UIA hit target/ancestor before admission. Provider errors can indicate uncertain outcomes; observe rather than replay. UIA focus verification is required for keyboard input, and password fields are rejected. Mouse input requires foreground and hit-test checks; click/drag/scroll also check the target image region. DPI context and current virtual-desktop topology are checked. Do not use on UAC, the secure desktop, minimized or obscured targets, and never work around denied permissions using execution tools.

The window is bound to HWND, PID, thread and process creation time. Local consent tickets cannot be created via MCP. Audit includes intent and outcome operation names but not typed text, raw keys, image bytes or coordinates. One latest preview and bounded recent history reside in memory. Safety checks narrow risk but cannot prevent all focus races, app-level actions, screenshots of sensitive content within an approved window, or effects of other execution tools.

## Verification

- `cargo test -p local-workspace-mcp-manager --lib computer_native::tests::real_semantic_provider_fixture -- --ignored --nocapture`: five real semantic patterns and state guards on a disposable WPF fixture (no global input).

- `cargo test -p local-workspace-mcp-manager --lib computer_use::tests`: pure guards.
- `cargo test -p local-workspace-mcp-manager --test mcp_integration computer_tools_require_local_session_even_with_full_access`: deny without a local session and with Pause.
- `cargo test -p local-workspace-mcp-manager --lib computer_native::tests::read_only_uia_fixtures -- --ignored --nocapture`: disposable WinForms/WPF control-tree tests; no input.
- `cargo test -p local-workspace-mcp-manager --test computer_use_windows -- --ignored --nocapture`: interactive disposable WinForms fixture. Run from an interactive desktop where the test window can become foreground; if denied, do not bypass foreground rules.
- `npm run verify:frontend-ux`: mocked IPC, consent/stop and responsive regression.

Initial Windows input qualification was blocked by the OS denying foreground activation. Read-only real WinForms/WPF tree tests succeeded. The opt-in `computer_native::tests::real_semantic_provider_fixture` test exercises actual Value, Invoke, Toggle, SelectionItem and ExpandCollapse provider behavior on a disposable WPF window, verifies Unicode using a callback and verifies already-satisfied guards; it does not qualify the full foreground-gated MCP path. Notepad, Explorer, VS Code, graphical browser and a separate Tauri fixture require further interactive qualification. No production deployment or installed app restart was performed.

## Qualification record — 2026-11-28

- Rust library: 273 passed, 2 opt-in tests excluded from the default run; all 10 Computer Use unit tests passed, including strict JSON decoding of all 14 action kinds, unknown-field rejection and keyboard Runtime ID identity.
- MCP integration: 43 passed on the final action schema, including local-session requirement, Pause and stable tool discovery.
- Opt-in native fixtures: 2 passed (WinForms/WPF read-only tree and WPF Value/Invoke/Toggle/SelectionItem/ExpandCollapse).
- Frontend: 43 unit tests passed; responsive UX verification passed with mocked IPC, including consent and session stop.
- Interactive WinForms end-to-end: FAILED at foreground activation, before global input. Windows denied activation in the execution context; no bypass was attempted.

Release qualification remains open. Use a disposable document or fixture on an interactive desktop, manually activate the locally approved target if Windows requires it, then verify the actual outcome after each action. Record pass/fail separately for Notepad (Unicode, caret, shortcuts), Explorer (navigation and selection without deleting files), VS Code (editor and command palette), a graphical browser (forms and scrolling), Tauri (native window and WebView), WPF (semantic controls) and WinForms (input and callback). Test multi-monitor/mixed-DPI geometry, stale observations, focus changes and Stop/Pause revocation. Do not infer a pass from a successful SendInput or UIA submission alone.

Do not mark the full interactive qualification passed or publish a release until these outstanding cases are verified. A diagnostic build for manual qualification is distinct from a production release.

## RC3 — physical capture and stable target identity (2026-11-29)

RC2 live testing reproduced screenshot geometry mismatch and stale geometry-based target identifiers on a changing two-display layout. XCap 0.9.8's GDI window capture resizes a bitmap before cropping border offsets, potentially clipping the returned image. RC3 uses exact physical display-region intersections for control observations when WindowsAndDisplays capture is authorized. The output remains limited to the selected window rectangle; off-display gaps are black. This visible-screen method may include overlapping content within the rectangle, so only use trusted displays. WindowsOnly scope retains window-only capture and rejects an unverified image mapping rather than silently using display pixels.

Eligible window IDs now bind HWND, PID, thread and process creation time instead of screen geometry. A move or resize requires a fresh observation, not a new ID. Old geometry-based target IDs are not accepted for standing-permission target selection; rediscover targets after upgrading. Monitor layout and scope are checked during observation and before input; a changed layout invalidates the frame, and points outside connected displays are rejected. Scope changes revoke standing Computer Use permission. No foreground, secure-desktop or local permission bypass is introduced.

Verification: 276 Rust library tests passed, 43 MCP integration tests passed, 2 screen-capture integration tests passed, 2 real native UIA fixture tests passed. Real WinForms end-to-end again failed at Windows foreground activation before input. A two-display live control test against the installed RC3 is still required; these tests do not establish that all apps or DPI configurations work.

## RC4 — application lifecycle and focus

RC3 live testing confirmed window observation, Unicode typing, mouse click/drag/double-click, UIA invoke/select/set-value and session revocation in File Explorer. The Best Notepad launch through a developer command did not persist because developer command trees are managed and terminated when the request ends. RC4 adds two separately permission-gated MCP tools:

- computer_list_apps: enumerate names of registered Start-menu .lnk shortcuts, without returning paths.
- computer_launch_app: launch an exact, unambiguous registered name using the desktop manager's Windows Shell open verb. No remote command-line arguments, paths, URI or elevation verb. Returns submission only; rediscover the actual window before interacting. Never launch again automatically after an uncertain result.

Minimized windows can retain their stable identity for selection and focus; restore uses ShowWindowAsync and documented SetForegroundWindow, with bounded foreground verification. Observation/input still requires a valid visible non-minimized foreground target. Windows can decline foreground activation; no OS policy bypass is implemented.

Standing permission remains off initially and is granted through the local Computer Use switch, not an MCP call. Pause, stop, disconnect and permission reduction remain authoritative. This version does not automatically re-enable control on restart.

Verification: 278 Rust library tests passed; MCP integration 43 passed on final source, including discovery and denial tests for the two new tools. Actual app launch persistence, minimized restoration and foreground switching must be verified on the installed RC4. Tool discovery must be refreshed after upgrading.

## RC5 — multi-process UI Automation and custom editors

RC4 reproduced Best Notepad (Tauri/WebView2) keyboard denial after a new empty tab was created. RC5 replaces the same-PID-only condition for related UIA providers with bounded raw UIA ancestry verification to the exact window, plus a live process lineage (PID and creation time) or an embedded child HWND relationship. The focused provider identity includes PID, creation time and runtime ID; semantic element identities also bind provider identity. Keyboard requires native focus inside the target HWND, positive UIA focus, non-password status, and a suitable accessible control. Custom text editors may expose Text, Value or legacy text roles. An opaque renderer container can be searched in bounded Raw View for a unique verified focused control; unknown, ambiguous and password/protected controls remain denied. No blind keyboard fallback, foreground policy bypass, or remote privilege elevation is introduced. Observation returns a non-sensitive keyboard_block_reason when keyboard verification fails.

Verification on final source: 280 Rust unit tests and 43 MCP integration tests passed. Real WinForms/WPF password suppression and native UIA patterns passed. Installed app read-only structural probe passed: Best Notepad 31 nodes, 23 verified foreign-provider nodes, one editor-like control; VS Code 80 nodes, one verified foreign-provider node and one editor-like control. Both were not foreground in the test context; no actual text injection was qualified. Isolated Chromium fixtures on Edge and Chrome did not expose the expected editor/password pair and remain failed; do not infer full Chromium support. RC5 is a diagnostic release candidate for interactive validation, not a production qualification. Refresh connector tool discovery if the two RC4 app tools are missing.

## RC6 — stable target selection and foreground recovery

RC5 live testing verified computer_list_apps (226 entries) and computer_launch_app for Best Notepad and VS Code. Windows declined foreground activation on both. RC5 could subsequently observe a different foreground window; RC6 pins the selected window identity through denied activation and session expiration. Explicit focus selection, ending a session, an admitted launch or local Stop changes/clears that selection as appropriate. A stale observation request cannot replace a newly selected target; generation and pin checks protect against concurrent target changes. Observations now carry target_id; remote status exposes target_id, target_foreground and current session_id. No input is permitted merely because a window is selected.

Restore a minimized window and wait for verified visible geometry before making one documented SetForegroundWindow request. On refusal, request bounded taskbar attention (three flashes) and ask the user to activate the selected window. Desktop Settings displays the waiting state; the agent must not observe or send input to a different window as a substitute. No forced-foreground workaround or automatic elevation is used. Local switch, Pause and Stop remain authoritative; standing permission still defaults off.

Verification: 281 Rust library tests (14 Computer Use tests), 43 MCP integration tests, frontend responsive smoke test with foreground waiting UI and stop, and two real native fixtures (including WinForms/WPF password suppression and semantic actions) passed. Live RC5 Best Notepad launch was repeated and foreground was still denied. RC6 must still be installed and tested interactively for activation and real Unicode input in Best Notepad and VS Code. Chromium editor/password fixture from RC5 remains unresolved. This is a candidate for qualification, not a claim of full unattended Windows automation.

## RC7 — explicit local activation and bounded readiness

The installed RC6 accepted live MCP requests and launched Best Notepad but Windows still refused foreground. RC6 correctly kept its target pinned and refused to observe the unrelated foreground window. RC7 adds the desktop-only Activate selected window action for the current session; it uses the same verified native activation flow and cannot grant or extend control. The button is only available while the selected session is active; a stale UI session ID is rejected. If activation fails, the user can still activate the selected window via its taskbar button.

computer_wait_for_window is a read-only MCP tool, bounded to 500–8000 ms, that returns readiness and current status for the exact session. It performs no input or activation, does not renew permission, and aborts on changed/expired sessions or Pause/Stop. A fresh matching observation remains required before input.

Verification: 282 Rust unit tests passed (including stale/revoked local activation and wait tests), 43 MCP integration tests passed (including reconnect and schema stability), responsive frontend mocked activation/stop passed, and two real native UIA/password/semantic fixtures passed. No live RC7 desktop activation or Best Notepad/VS Code keyboard end-to-end pass has been established. Chromium and multi-display qualification remain open. Windows foreground policy and local grant requirements remain unchanged. No change to tunnel implementation in this iteration; public endpoint lifecycle must be verified after installation.

### RC7 qualification follow-up — 2026-11-29

The running desktop executable does not match the RC7 release binary hash and lacks the RC7 wait/activation identifiers. Do not attribute live RC6 behavior to RC7. Connection integration: 6/6 passed (mock sidecar lifecycle; not live public Funnel activation). Added a test-only Chromium accessibility-enabled fixture with its own temporary profile and --force-renderer-accessibility; no installed browser preferences or production behavior changed. The forced-accessibility fixture passed, and the independent default-mode Chromium fixture passed twice afterward. Both verified accessible custom editor discovery and password suppression, without input injection. Editor provider was same-process in those Chromium runs. Earlier failures remain evidence of possible environment-dependent discovery; do not claim universal Chromium support. Installed editor structural probe passed again: Best Notepad 37 nodes, two editor-like controls, 28 verified foreign-provider nodes; VS Code 80 nodes, one editor-like control, one verified foreign-provider node. Neither was foreground. Keyboard end-to-end and multi-display control remain unqualified. No runtime code was modified and no new installer is needed for this test-only change. Install the existing RC7 candidate and validate the exact target, local activation, readiness tool, Unicode input and actual visible results.

## RC8 — expired pinned-session recovery (2026-11-29)

The installed process was still RC6 by binary hash and missing RC7 identifiers; no live RC7 or RC8 keyboard outcome is claimed. RC7's local activation button was disabled after expiry even with a pinned target. RC8 binds that button to a desktop-only selection nonce, retained for the same pin across session renewal, invalidated on target change, launch, stop, end or fresh authorization. The existing computer_focus call without a target can renew the same pinned window under standing permission; it cannot silently select another foreground window. It binds active-session focus to the captured session ID. Status now distinguishes unavailable targets (closed or identity no longer valid) from available background windows. No new permission grant, password bypass or Windows foreground-policy bypass; default OFF remains.

Verification: 282 library unit tests, 43 MCP integration tests, 6 connection integration tests, frontend mocked expired-session activation/stop and responsive smoke tests passed. The new real WinForms pin-renewal fixture passed (session renewal, stale session rejection, closed-target detection and revocation; no input). WinForms/WPF password and native semantic fixtures and installed Best Notepad/VS Code structural probe passed. However both Chromium fixtures failed on this iteration after prior passes; the expected editor/password controls were absent. Chromium discovery is still intermittent and keyboard end-to-end for Best Notepad/VS Code and multi-monitor remain unqualified. No tunnel implementation edits; connection tests are not proof of public Funnel health after upgrade.








