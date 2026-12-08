//! MCP tool server: 7 workspace-scoped file tools behind the fail-closed
//! audit pipeline.
//!
//! Note: requests rmcp rejects before reaching a handler (malformed args,
//! unknown tool names) produce a protocol error with no audit row; the
//! one-audit-row-per-request guarantee covers requests that reach these
//! handlers. Flagged for spec Task 15 ruling.

use crate::{
    browser::mcp::{
        LightpandaClickArgs, LightpandaConsoleLogsArgs, LightpandaDetectFormsArgs,
        LightpandaEvaluateArgs, LightpandaExtractArgs, LightpandaFillArgs,
        LightpandaFindElementArgs, LightpandaGetCookiesArgs, LightpandaGetEnvArgs,
        LightpandaGetUrlArgs, LightpandaGotoArgs, LightpandaHoverArgs, LightpandaHtmlArgs,
        LightpandaInteractiveElementsArgs, LightpandaLinksArgs, LightpandaMarkdownArgs,
        LightpandaNodeDetailsArgs, LightpandaPressArgs, LightpandaSaveArgs, LightpandaScrollArgs,
        LightpandaSearchArgs, LightpandaSelectOptionArgs, LightpandaSessionCloseArgs,
        LightpandaSessionListArgs, LightpandaSessionNewArgs, LightpandaSetCheckedArgs,
        LightpandaStructuredDataArgs, LightpandaTreeArgs, LightpandaWaitForScriptArgs,
        LightpandaWaitForSelectorArgs, LightpandaWaitForStateArgs,
    },
    mcp_diagnostics::McpDiagnostics,
    screen_capture::{
        filter_targets_for_scope, CaptureTarget, CapturedImage, ScreenCaptureProvider,
        SystemScreenCaptureProvider,
    },
};
use axum::{extract::State, middleware, response::Response, Router};
use base64::Engine as _;
use lc_core::error::ErrorCode;
use lc_core::pipeline::{Audited, RequiredCapability};
use lc_core::{error::CoreError, CoreServices};
use rmcp::{
    handler::server::{
        common::schema_for_output, router::prompt::PromptRouter, wrapper::Parameters,
    },
    model::{
        CallToolResult, ContentBlock, ListResourcesResult, ReadResourceRequestParams,
        ReadResourceResponse, ReadResourceResult, Resource, ResourceContents, ServerCapabilities,
        ServerInfo,
    },
    prompt_handler, tool, tool_handler, tool_router,
    transport::streamable_http_server::{
        session::never::NeverSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
    ServerHandler,
};
use std::sync::{Arc, OnceLock};

/// Builds a success result carrying both the pretty-printed text (for
/// clients that ignore schemas) and the typed `structuredContent` payload
/// (for clients that validate against the tool's outputSchema).
fn ok_structured<T: serde::Serialize>(v: &T) -> CallToolResult {
    let json = serde_json::to_value(v).unwrap_or(serde_json::Value::Null);
    let mut r = ok_json(&json);
    r.structured_content = Some(json);
    r
}

/// Serializes a CoreError as an `isError` tool result carrying the stable
/// error code.
fn err_result(e: &CoreError) -> CallToolResult {
    let payload = serde_json::json!({
        "code": e.code.as_str(),
        "message": e.message,
        "detail": e.detail,
    });
    CallToolResult::error(vec![ContentBlock::text(payload.to_string())])
}

fn ok_json<T: serde::Serialize>(v: &T) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string_pretty(v).unwrap_or_default(),
    )])
}

#[derive(Clone)]
pub struct WorkspaceServer {
    core: Arc<CoreServices>,
    agent_policy: Arc<crate::settings::AgentPolicyState>,
    agent_settings: Arc<crate::settings::AgentSettingsController>,
    browser: Arc<dyn crate::browser::lightpanda::BrowserNativeCaller>,
    capture_provider: Arc<dyn ScreenCaptureProvider>,
    mcp_diagnostics: Arc<McpDiagnostics>,
    handler_instance_id: u64,
    pub(crate) prompt_router: PromptRouter<Self>,
}

/// Client-facing workspace summary. Deliberately omits `root_path`: the
/// absolute filesystem location is manager-UI information, not something the
/// MCP client needs.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct WorkspaceSummary {
    pub id: String,
    pub name: String,
    pub can_read: bool,
    pub can_write: bool,
    pub can_execute: bool,
    pub execution_mode: lc_core::models::ExecutionMode,
}

fn summary_of(ws: &lc_core::models::Workspace) -> WorkspaceSummary {
    WorkspaceSummary {
        id: ws.id.clone(),
        name: ws.name.clone(),
        can_read: ws.can_read,
        can_write: ws.can_write,
        can_execute: ws.can_execute,
        execution_mode: ws.execution_mode,
    }
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct AgentPolicyOutput {
    pub mode: crate::settings::AgentMode,
    pub paused: bool,
    pub unrestricted_access: bool,
    pub screen_capture_enabled: bool,
    pub capture_scope: crate::settings::CaptureScope,
    pub visual_verification: bool,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct EmptyArgs {}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct UpdateAgentSettingsOutput {
    pub mode: crate::settings::AgentMode,
    pub screen_capture_enabled: bool,
    pub capture_scope: crate::settings::CaptureScope,
    pub visual_verification: bool,
    pub changed_fields: Vec<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct CaptureScreenArgs {
    pub target_id: String,
    #[serde(default)]
    pub max_edge: Option<u32>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct CaptureMetadataOutput {
    pub target_id: String,
    pub target_kind: crate::screen_capture::CaptureTargetKind,
    pub name: String,
    pub application: Option<String>,
    pub original_width: u32,
    pub original_height: u32,
    pub returned_width: u32,
    pub returned_height: u32,
    pub encoded_bytes: usize,
    pub sha256: String,
}

// ---- argument structs (all take workspace_id first) ----

fn default_dot() -> String {
    ".".into()
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ListDirArgs {
    pub workspace_id: String,
    /// Path relative to the workspace root, e.g. "." or "src"
    #[serde(default = "default_dot")]
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct FindArgs {
    pub workspace_id: String,
    /// Glob pattern relative to the workspace root, e.g. "**/*.rs"
    pub pattern: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct SearchArgs {
    pub workspace_id: String,
    pub query: String,
    /// Restrict search to this subtree
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub case_sensitive: bool,
    /// Treat query as a regular expression (default: literal text)
    #[serde(default)]
    pub is_regex: bool,
    #[serde(default)]
    pub max_results: Option<usize>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ReadArgs {
    pub workspace_id: String,
    pub path: String,
    #[serde(default)]
    pub offset_line: Option<u64>,
    #[serde(default)]
    pub max_lines: Option<u64>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct ReadManyArgs {
    pub workspace_id: String,
    /// Up to 8 paths relative to the workspace root
    pub paths: Vec<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct CreateArgs {
    pub workspace_id: String,
    pub path: String,
    pub content: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct PatchArgs {
    pub workspace_id: String,
    pub path: String,
    /// Exact text to replace; must occur exactly once in the current file
    pub old_string: String,
    pub new_string: String,
    /// sha256 revision from the last read_file of this path
    pub base_revision: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct RunCommandArgs {
    pub workspace_id: String,
    /// Approved command basename, e.g. "git" — never a path
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Working directory relative to the workspace root (default ".")
    #[serde(default)]
    pub cwd: Option<String>,
    /// Kill the process tree after this many milliseconds (max 600000)
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct RunPowerShellArgs {
    pub workspace_id: String,
    /// PowerShell script executed via stdin (requires FullPowerShell mode)
    pub script: String,
    /// Working directory relative to the workspace root (default ".")
    #[serde(default)]
    pub cwd: Option<String>,
    /// Kill the process tree after this many milliseconds (max 600000)
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// Client-facing mirror of the runner's `ExecutionResult` (which stays
/// policy-internal and unserialized). ChatGPT gets partial output on timeout.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct ExecutionOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub duration_ms: u64,
}

/// Maps a runner/policy failure to a stable CoreError. PolicyError codes that
/// are already stable pass through as-is (`COMMAND_NOT_ALLOWED`,
/// `INVALID_ARGUMENT`, and Core-inherited codes like
/// `PATH_OUTSIDE_WORKSPACE`); anything else is an execution failure.
fn execution_error(e: crate::execution::policy::PolicyError) -> CoreError {
    match e.code {
        "COMMAND_NOT_ALLOWED" => CoreError::new(ErrorCode::CommandNotAllowed, e.message),
        "COMMAND_CANCELLED" => CoreError::new(ErrorCode::CommandCancelled, e.message),
        "INVALID_ARGUMENT" => CoreError::new(ErrorCode::InvalidArgument, e.message),
        "PATH_OUTSIDE_WORKSPACE" => CoreError::new(ErrorCode::PathOutsideWorkspace, e.message),
        _ => CoreError::new(ErrorCode::ExecutionFailed, e.message),
    }
}

/// Builds the public `isError` result for a valid upstream JSON-RPC tool
/// error, preserving the upstream numeric code and message for the authorized
/// caller. Audit stores only the numeric code, never the raw message.
fn upstream_rpc_result(code: i64, message: &str) -> CallToolResult {
    let payload = serde_json::json!({ "upstream_code": code, "message": message });
    CallToolResult::error(vec![ContentBlock::text(payload.to_string())])
}

/// Writes the one fail-closed audit row for a native browser call and returns
/// the public result. An audit failure fails closed and is never replayed.
fn finish_native(
    core: &CoreServices,
    op: &str,
    outcome: crate::browser::audit::NativeCallOutcome,
    detail: Option<serde_json::Value>,
    public: CallToolResult,
) -> CallToolResult {
    if let Err(audit_error) =
        crate::browser::audit::record_native_browser_call(core, op, outcome, detail)
    {
        return err_result(&audit_error);
    }
    public
}

// The #[tool_router] macro generates an associated `Self::tool_router()`
// consumed by #[tool_handler]; no runtime field is needed.
#[tool_router]
impl WorkspaceServer {
    pub fn new(
        core: Arc<CoreServices>,
        agent_policy: Arc<crate::settings::AgentPolicyState>,
        agent_settings: Arc<crate::settings::AgentSettingsController>,
        browser: Arc<dyn crate::browser::lightpanda::BrowserNativeCaller>,
        capture_provider: Arc<dyn ScreenCaptureProvider>,
    ) -> Self {
        Self::new_with_diagnostics(
            core,
            agent_policy,
            agent_settings,
            browser,
            capture_provider,
            Arc::new(McpDiagnostics::new()),
        )
    }

    pub fn new_with_diagnostics(
        core: Arc<CoreServices>,
        agent_policy: Arc<crate::settings::AgentPolicyState>,
        agent_settings: Arc<crate::settings::AgentSettingsController>,
        browser: Arc<dyn crate::browser::lightpanda::BrowserNativeCaller>,
        capture_provider: Arc<dyn ScreenCaptureProvider>,
        mcp_diagnostics: Arc<McpDiagnostics>,
    ) -> Self {
        let tools = Self::public_tools();
        static FINGERPRINT: OnceLock<(usize,String)> = OnceLock::new();
        let fingerprint = FINGERPRINT.get_or_init(|| crate::mcp_diagnostics::schema_fingerprint(tools));
        let handler_instance_id = mcp_diagnostics.register_handler_with_fingerprint(tools, fingerprint);
        Self {
            core,
            agent_policy,
            agent_settings,
            browser,
            capture_provider,
            mcp_diagnostics,
            handler_instance_id,
            prompt_router: crate::agent_skills::workspace_prompt_router(),
        }
    }

    /// The schema fingerprint and the discovery response must describe exactly
    /// the same public tool list, including UI metadata and stable ordering.
    fn cached_tool_router() -> &'static rmcp::handler::server::router::tool::ToolRouter<Self> {
        static ROUTER: OnceLock<rmcp::handler::server::router::tool::ToolRouter<WorkspaceServer>> = OnceLock::new();
        ROUTER.get_or_init(Self::tool_router)
    }

    fn public_tools() -> &'static [rmcp::model::Tool] {
        static TOOLS: OnceLock<Vec<rmcp::model::Tool>> = OnceLock::new();
        TOOLS.get_or_init(|| {
        let mut tools = Self::cached_tool_router().list_all();
        for tool in tools.iter_mut().filter(|tool| matches!(tool.name.as_ref(), "capture_screen" | "test_screenshot_viewer")) {
            let uri = if tool.name == "capture_screen" { SCREENSHOT_UI_URI } else { UI_PROBE_URI };
            let mut meta = tool.meta.take().unwrap_or_default();
            meta.0.insert(
                "ui".into(),
                serde_json::json!({ "resourceUri": uri }),
            );
            meta.0.insert(
                "openai/outputTemplate".into(),
                uri.into(),
            );
            tool.meta = Some(meta);
        }
        tools.sort_by(|a,b|a.name.cmp(&b.name));
        tools
        })
    }

    /// Common path for every `browser_lightpanda_*` handler: pause gate, split
    /// the `session_id` routing metadata, run the navigation URL policy, build
    /// content-free audit metadata, forward to the native caller, and forward
    /// the native result / JSON-RPC error unchanged.
    async fn native_tool_call<T: serde::Serialize>(
        &self,
        public_op: &str,
        native_tool: &'static str,
        args: &T,
    ) -> CallToolResult {
        use crate::browser::http::UpstreamToolResponse;
        use crate::browser::mcp::{
            safe_native_audit_detail, split_session_route, validate_native_navigation,
        };

        if self.core.pause.is_paused() {
            let err = CoreError::new(ErrorCode::AccessPaused, "access is paused by the user");
            let public = err_result(&err);
            return finish_native(
                &self.core,
                public_op,
                crate::browser::audit::NativeCallOutcome::Local(&err),
                None,
                public,
            );
        }
        let (session_id, native_args) = match split_session_route(args) {
            Ok(value) => value,
            Err(err) => {
                let public = err_result(&err);
                return finish_native(
                    &self.core,
                    public_op,
                    crate::browser::audit::NativeCallOutcome::Local(&err),
                    None,
                    public,
                );
            }
        };
        if let Err(err) = validate_native_navigation(native_tool, &native_args) {
            let public = err_result(&err);
            return finish_native(
                &self.core,
                public_op,
                crate::browser::audit::NativeCallOutcome::Local(&err),
                None,
                public,
            );
        }
        let mut detail = safe_native_audit_detail(native_tool, &native_args, session_id.as_deref());
        let response = self
            .browser
            .call_native(native_tool, native_args, session_id.as_deref())
            .await;
        match response {
            Ok(UpstreamToolResponse::Result(result)) => {
                let is_error = result.is_error == Some(true);
                finish_native(
                    &self.core,
                    public_op,
                    crate::browser::audit::NativeCallOutcome::Native { is_error },
                    Some(detail),
                    result,
                )
            }
            Ok(UpstreamToolResponse::JsonRpcError { code, message, .. }) => {
                if let Some(obj) = detail.as_object_mut() {
                    obj.insert("upstream_code".into(), serde_json::json!(code));
                }
                let public = upstream_rpc_result(code, &message);
                finish_native(
                    &self.core,
                    public_op,
                    crate::browser::audit::NativeCallOutcome::UpstreamRpc,
                    Some(detail),
                    public,
                )
            }
            Err(err) => {
                let public = err_result(&err);
                finish_native(
                    &self.core,
                    public_op,
                    crate::browser::audit::NativeCallOutcome::Local(&err),
                    Some(detail),
                    public,
                )
            }
        }
    }

    #[tool(
        description = "Navigate the session to an http(s) URL. Native Lightpanda goto; optional timeout (ms) and waitUntil load state.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_goto(
        &self,
        Parameters(a): Parameters<LightpandaGotoArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_goto", "goto", &a)
            .await
    }

    #[tool(
        description = "Run a web search in the session. Native Lightpanda search; optional timeout (ms).",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_search(
        &self,
        Parameters(a): Parameters<LightpandaSearchArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_search", "search", &a)
            .await
    }

    #[tool(
        description = "Return the current page (or one element, or a navigated URL) as Markdown. Optional selector/backendNodeId/maxBytes/url/timeout.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_markdown(
        &self,
        Parameters(a): Parameters<LightpandaMarkdownArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_markdown", "markdown", &a)
            .await
    }

    #[tool(
        description = "Return the current page (or one element, or a navigated URL) as raw HTML. Optional selector/backendNodeId/url/timeout.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_html(
        &self,
        Parameters(a): Parameters<LightpandaHtmlArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_html", "html", &a)
            .await
    }

    #[tool(
        description = "List links on the current page, optionally navigating to a URL first. Optional url/timeout.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_links(
        &self,
        Parameters(a): Parameters<LightpandaLinksArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_links", "links", &a)
            .await
    }

    #[tool(
        description = "Evaluate a JavaScript script in the page and return the native result. Optional url/timeout/save. The script is passed to Lightpanda unchanged.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_evaluate(
        &self,
        Parameters(a): Parameters<LightpandaEvaluateArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_evaluate", "evaluate", &a)
            .await
    }

    #[tool(
        description = "Extract structured data using a native Lightpanda extraction schema string. Optional save.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_extract(
        &self,
        Parameters(a): Parameters<LightpandaExtractArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_extract", "extract", &a)
            .await
    }

    #[tool(
        description = "Return the accessibility/DOM tree. Optional url/timeout/backendNodeId/maxDepth.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_tree(
        &self,
        Parameters(a): Parameters<LightpandaTreeArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_tree", "tree", &a)
            .await
    }

    #[tool(
        description = "Return details for one backend node id, including a usable CSS selector.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_node_details(
        &self,
        Parameters(a): Parameters<LightpandaNodeDetailsArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_node_details", "nodeDetails", &a)
            .await
    }

    #[tool(
        description = "List interactive elements on the page. Optional url/timeout.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_interactive_elements(
        &self,
        Parameters(a): Parameters<LightpandaInteractiveElementsArgs>,
    ) -> CallToolResult {
        self.native_tool_call(
            "browser_lightpanda_interactive_elements",
            "interactiveElements",
            &a,
        )
        .await
    }

    #[tool(
        description = "Extract structured data from the page. Optional url/timeout.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_structured_data(
        &self,
        Parameters(a): Parameters<LightpandaStructuredDataArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_structured_data", "structuredData", &a)
            .await
    }

    #[tool(
        description = "Detect forms and their fields on the page. Optional url/timeout.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_detect_forms(
        &self,
        Parameters(a): Parameters<LightpandaDetectFormsArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_detect_forms", "detectForms", &a)
            .await
    }

    #[tool(
        description = "Click an element by CSS selector or backendNodeId.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_click(
        &self,
        Parameters(a): Parameters<LightpandaClickArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_click", "click", &a)
            .await
    }

    #[tool(
        description = "Fill an input identified by selector or backendNodeId with a value.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_fill(
        &self,
        Parameters(a): Parameters<LightpandaFillArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_fill", "fill", &a)
            .await
    }

    #[tool(
        description = "Scroll the window or one node. Optional backendNodeId/x/y.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_scroll(
        &self,
        Parameters(a): Parameters<LightpandaScrollArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_scroll", "scroll", &a)
            .await
    }

    #[tool(
        description = "Wait until a CSS selector matches. Optional timeout (ms).",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_wait_for_selector(
        &self,
        Parameters(a): Parameters<LightpandaWaitForSelectorArgs>,
    ) -> CallToolResult {
        self.native_tool_call(
            "browser_lightpanda_wait_for_selector",
            "waitForSelector",
            &a,
        )
        .await
    }

    #[tool(
        description = "Wait until a JavaScript expression is truthy. Optional timeout (ms). The script is passed to Lightpanda unchanged.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_wait_for_script(
        &self,
        Parameters(a): Parameters<LightpandaWaitForScriptArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_wait_for_script", "waitForScript", &a)
            .await
    }

    #[tool(
        description = "Wait for a page load state (load/domcontentloaded/networkalmostidle/networkidle/done). Optional timeout (ms).",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_wait_for_state(
        &self,
        Parameters(a): Parameters<LightpandaWaitForStateArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_wait_for_state", "waitForState", &a)
            .await
    }

    #[tool(
        description = "Hover an element by selector or backendNodeId.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_hover(
        &self,
        Parameters(a): Parameters<LightpandaHoverArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_hover", "hover", &a)
            .await
    }

    #[tool(
        description = "Press a key, optionally targeting an element by selector or backendNodeId.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_press(
        &self,
        Parameters(a): Parameters<LightpandaPressArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_press", "press", &a)
            .await
    }

    #[tool(
        description = "Select an option in a <select> by selector or backendNodeId.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_select_option(
        &self,
        Parameters(a): Parameters<LightpandaSelectOptionArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_select_option", "selectOption", &a)
            .await
    }

    #[tool(
        description = "Set the checked state of a checkbox/radio by selector or backendNodeId. checked defaults to true.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_set_checked(
        &self,
        Parameters(a): Parameters<LightpandaSetCheckedArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_set_checked", "setChecked", &a)
            .await
    }

    #[tool(
        description = "Find an element by ARIA role and/or accessible name.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_find_element(
        &self,
        Parameters(a): Parameters<LightpandaFindElementArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_find_element", "findElement", &a)
            .await
    }

    #[tool(
        description = "Return and drain buffered console logs for the session.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_console_logs(
        &self,
        Parameters(a): Parameters<LightpandaConsoleLogsArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_console_logs", "consoleLogs", &a)
            .await
    }

    #[tool(
        description = "Return the current page URL of the session.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_get_url(
        &self,
        Parameters(a): Parameters<LightpandaGetUrlArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_get_url", "getUrl", &a)
            .await
    }

    #[tool(
        description = "Return cookies, optionally filtered by url, or all cookies when all=true.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_get_cookies(
        &self,
        Parameters(a): Parameters<LightpandaGetCookiesArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_get_cookies", "getCookies", &a)
            .await
    }

    #[tool(
        description = "Read a Lightpanda LP_* environment variable by name.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_get_env(
        &self,
        Parameters(a): Parameters<LightpandaGetEnvArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_get_env", "getEnv", &a)
            .await
    }

    #[tool(
        description = "Save a PandaScript to the runtime's script directory under a relative path.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_save(
        &self,
        Parameters(a): Parameters<LightpandaSaveArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_save", "save", &a)
            .await
    }

    #[tool(
        description = "Create a new isolated Lightpanda browsing session, optionally named.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_session_new(
        &self,
        Parameters(a): Parameters<LightpandaSessionNewArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_session_new", "session_new", &a)
            .await
    }

    #[tool(
        description = "List active Lightpanda sessions.",
        annotations(read_only_hint = true)
    )]
    async fn browser_lightpanda_session_list(
        &self,
        Parameters(a): Parameters<LightpandaSessionListArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_session_list", "session_list", &a)
            .await
    }

    #[tool(
        description = "Close a named Lightpanda session. The default session cannot be closed.",
        annotations(read_only_hint = false)
    )]
    async fn browser_lightpanda_session_close(
        &self,
        Parameters(a): Parameters<LightpandaSessionCloseArgs>,
    ) -> CallToolResult {
        self.native_tool_call("browser_lightpanda_session_close", "session_close", &a)
            .await
    }

    #[tool(
        description = "Read the live Local Workspaces agent/privacy policy before acting. Returns Agent mode, screen-capture authorization/scope, visual-verification preference, Pause state, and unrestricted-access state. Pause remains authoritative and denies the call when active.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<AgentPolicyOutput>()
    )]
    fn get_agent_policy(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        let paused = self.core.pause.is_paused();
        let audited: Result<AgentPolicyOutput, CoreError> = if paused {
            Err(CoreError::new(
                ErrorCode::AccessPaused,
                "access is paused by the user",
            ))
        } else {
            let snapshot = self.agent_policy.snapshot();
            Ok(AgentPolicyOutput {
                mode: snapshot.mode,
                paused,
                unrestricted_access: self.core.unrestricted.get(),
                screen_capture_enabled: snapshot.screen_capture_enabled,
                capture_scope: snapshot.capture_scope,
                visual_verification: snapshot.visual_verification,
            })
        };
        let decision = match &audited {
            Ok(_) => "allow",
            Err(e) if e.code == ErrorCode::AccessPaused => "deny",
            Err(_) => "error",
        };
        let detail = audited.as_ref().ok().map(|p| {
            serde_json::json!({
                "mode": p.mode,
                "screen_capture_enabled": p.screen_capture_enabled,
                "capture_scope": p.capture_scope,
                "visual_verification": p.visual_verification,
                "unrestricted": p.unrestricted_access,
            })
        });
        if let Err(e) = lc_core::audit::record_simple(
            &self.core.db,
            "mcp",
            Some("get_agent_policy"),
            None,
            "get_agent_policy",
            decision,
            audited.as_ref().err().map(|e| e.code.as_str()),
            None,
            detail,
        ) {
            return err_result(&e);
        }
        match audited {
            Ok(policy) => ok_structured(&policy),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Update only non-escalating Local Workspaces Agent preferences. Agent mode and visual-verification preference may change freely; screen capture may be disabled and capture scope may be narrowed to windows_only. This tool cannot enable screen capture, broaden capture scope, enable unrestricted access, grant workspace permissions, change connection identity, or modify secrets. Those privilege increases require the user to use desktop Settings.",
        annotations(read_only_hint = false),
        output_schema = schema_for_output::<UpdateAgentSettingsOutput>()
    )]
    fn update_agent_settings(
        &self,
        Parameters(a): Parameters<crate::settings::AgentSettingsPatch>,
    ) -> CallToolResult {
        let mut requested_fields = Vec::new();
        if a.agent_mode.is_some() {
            requested_fields.push("agent_mode");
        }
        if a.screen_capture_enabled.is_some() {
            requested_fields.push("screen_capture_enabled");
        }
        if a.capture_scope.is_some() {
            requested_fields.push("capture_scope");
        }
        if a.visual_verification.is_some() {
            requested_fields.push("visual_verification");
        }

        let changed: Result<crate::settings::AgentSettingsChange, CoreError> =
            if self.core.pause.is_paused() {
                Err(CoreError::new(
                    ErrorCode::AccessPaused,
                    "access is paused by the user",
                ))
            } else {
                self.agent_settings.update_audited(a, |change| {
                    lc_core::audit::record_simple(&self.core.db,"mcp",Some("update_agent_settings"),None,"update_agent_settings","allow",None,None,Some(serde_json::json!({
                        "changed_fields":change.changed_fields,
                        "mode":change.current.agent_mode,
                        "screen_capture_enabled":change.current.screen_capture_enabled,
                        "capture_scope":change.current.capture_scope,
                        "visual_verification":change.current.visual_verification,
                    })))
                })
            };

        if let Err(e)=&changed {
            let decision=if matches!(e.code,ErrorCode::AccessPaused|ErrorCode::SettingsElevationRequiresUser) {"deny"} else {"error"};
            if let Err(audit_error)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("update_agent_settings"),None,"update_agent_settings",decision,Some(e.code.as_str()),None,Some(serde_json::json!({"requested_fields":requested_fields}))) {
                return err_result(&audit_error);
            }
        }

        if !self.agent_policy.snapshot().screen_capture_enabled || changed.as_ref().is_ok_and(|c| c.changed_fields.iter().any(|f| *f == "capture_scope")) { self.mcp_diagnostics.computer.stop(); }
        match changed {
            Ok(change) => ok_structured(&UpdateAgentSettingsOutput {
                mode: change.current.agent_mode,
                screen_capture_enabled: change.current.screen_capture_enabled,
                capture_scope: change.current.capture_scope,
                visual_verification: change.current.visual_verification,
                changed_fields: change
                    .changed_fields
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            }),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "List locally installed Start menu application shortcut names. Requires locally enabled Computer Use. Use an exact unique name with computer_launch_app; no paths are returned.",
        annotations(read_only_hint = true)
    )]
    async fn computer_list_apps(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        let (d,c,p)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone());
        let result=tokio::task::spawn_blocking(move||d.computer.list_apps(&c,&p)).await.unwrap_or_else(|_|Err(crate::computer_use::fail("Application discovery worker failed")));
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_list_apps"),None,"computer_list_apps",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok(apps)=>ok_structured(&serde_json::json!({"apps":apps})),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Launch a locally installed Start menu application using its exact unique name from computer_list_apps. Requires locally enabled Computer Use; no paths, commands, arguments or elevation verbs. Returns launch submission, not proof of a visible window. Rediscover targets, focus and observe afterward."
    )]
    async fn computer_launch_app(&self, Parameters(args): Parameters<crate::computer_use::LaunchAppArgs>) -> CallToolResult {
        let (d,c,p)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone());
        struct CancelLaunch(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for CancelLaunch{fn drop(&mut self){self.0.store(true,std::sync::atomic::Ordering::Release);}}
        let cancel=CancelLaunch(Arc::new(std::sync::atomic::AtomicBool::new(false)));let flag=cancel.0.clone();
        let result=tokio::task::spawn_blocking(move||d.computer.launch_app(&c,&p,args,&flag)).await.unwrap_or_else(|_|Err(crate::computer_use::fail("Launch worker failed; inspect actual state before retry")));
        if let Err(_)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_launch_app"),None,"computer_launch_app",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&crate::computer_use::fail("Launch audit failed; inspect actual state before retry"));}
        match result{Ok(receipt)=>ok_structured(&receipt),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Get non-sensitive Computer Use readiness: whether desktop standing permission is enabled, whether a target session exists, remaining time, actions, busy state and whether a fresh observation is available. Cannot grant permissions.",
        annotations(read_only_hint = true)
    )]
    fn computer_session_status(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        let result=self.mcp_diagnostics.computer.remote_status(&self.core,&self.agent_policy);
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_session_status"),None,"computer_session_status",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok(v)=>ok_structured(&v),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Search only the latest unused authorized Computer Use observation by optional case-insensitive name substring, exact role and/or exact supported pattern. Requires session_id and observation_id. Returns matching visible elements; does not navigate or perform input.",
        annotations(read_only_hint = true)
    )]
    async fn computer_find_elements(&self, Parameters(args): Parameters<crate::computer_use::FindElementsArgs>) -> CallToolResult {
        let (d,c,p)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone());
        let result=tokio::task::spawn_blocking(move||d.computer.find_elements(&c,&p,args)).await.unwrap_or_else(|_|Err(crate::computer_use::fail("Element search worker failed")));
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_find_elements"),None,"computer_find_elements",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok(v)=>ok_structured(&serde_json::json!({"elements":v,"source":"latest observation; not a live query"})),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Wait up to 500–8000 ms for the exact current Computer Use session's window to become foreground. Read-only, no activation or input. Returns ready and status; aborts on session change, expiry, Pause or revocation. Observe before input.",
        annotations(read_only_hint = true)
    )]
    async fn computer_wait_for_window(&self, Parameters(args): Parameters<crate::computer_use::WaitWindowArgs>) -> CallToolResult {
        let result: Result<serde_json::Value,lc_core::error::CoreError>=async {
            args.validate()?;
            let deadline=std::time::Instant::now()+std::time::Duration::from_millis(args.timeout_ms);
            loop {
                let status=self.mcp_diagnostics.computer.window_wait_status(&self.core,&self.agent_policy,&args.session_id)?;
                let ready=status.target_foreground==Some(true)&&!status.busy;
                if ready||std::time::Instant::now()>=deadline {
                    return Ok(serde_json::json!({"ready":ready,"status":status}));
                }
                tokio::time::sleep(std::time::Duration::from_millis(200).min(deadline.saturating_duration_since(std::time::Instant::now()))).await;
            }
        }.await;
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_wait_for_window"),None,"computer_wait_for_window",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok(v)=>ok_structured(&v),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Wait for a visible matching element in the approved foreground window. Requires session_id and a non-empty name substring, role or pattern. Bounded to 500–8000 ms soft timeout and at most four fresh observations; no input. Returns matched flag and the latest screenshot/tree, never retries an action.",
        annotations(read_only_hint = true)
    )]
    async fn computer_wait_for_element(&self, Parameters(args): Parameters<crate::computer_use::WaitElementArgs>) -> CallToolResult {
        let result=async {
            args.validate()?;
            let deadline=std::time::Instant::now()+std::time::Duration::from_millis(args.timeout_ms);
            for attempt in 0..4 {
                let (d,c,p,provider,id)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone(),self.capture_provider.clone(),args.session_id.clone());
                let (meta,png)=tokio::task::spawn_blocking(move||d.computer.observe(&c,&p,provider.as_ref(),Some(&id))).await.map_err(|_|crate::computer_use::fail("Wait observation worker failed"))??;
                let matched=meta.elements.iter().filter(|e|args.matches(e)).map(|e|e.id).collect::<Vec<_>>();
                if !matched.is_empty()||attempt==3||std::time::Instant::now()>=deadline{
                    return Ok((meta,png,matched));
                }
                tokio::time::sleep(std::time::Duration::from_millis(500).min(deadline.saturating_duration_since(std::time::Instant::now()))).await;
            }
            Err(crate::computer_use::fail("Wait ended unexpectedly"))
        }.await;
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_wait_for_element"),None,"computer_wait_for_element",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok((meta,png,ids))=>CallToolResult::success(vec![ContentBlock::image(png,"image/png"),ContentBlock::text(serde_json::json!({"matched":!ids.is_empty(),"element_ids":ids,"observation":meta}).to_string())]),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "End the current target session using its session_id and invalidate its observations. Does not turn off desktop standing permission; only local Settings, Pause or disconnect can revoke that permission. Already submitted actions cannot be undone."
    )]
    fn computer_end_session(&self, Parameters(args): Parameters<crate::computer_use::EndSessionArgs>) -> CallToolResult {
        let result=self.mcp_diagnostics.computer.end_session(args);
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_end_session"),None,"computer_end_session",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok(())=>ok_structured(&serde_json::json!({"ended":true})),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Observe the selected window; if no target has been selected, use the foreground window with desktop Computer Use enabled. Never silently switch to another window after a failed focus. The target must be foreground. Returns screenshot coordinates, a one-use observation ID and a bounded UI Automation tree. Input remains bound to that window and frame. Use after every computer_action.",
        annotations(read_only_hint = true)
    )]
    async fn computer_observe(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        let (d,c,p,provider)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone(),self.capture_provider.clone());
        let result=tokio::task::spawn_blocking(move||d.computer.observe(&c,&p,provider.as_ref(),None)).await
            .unwrap_or_else(|_|Err(crate::computer_use::fail("Observation worker failed")));
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_observe"),None,"computer_observe",
            if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{
            Ok((meta,png))=>CallToolResult::success(vec![ContentBlock::image(png,"image/png"),ContentBlock::text(serde_json::to_string(&meta).unwrap_or_default())]),
            Err(e)=>err_result(&e)
        }
    }

    #[tool(
        description = "Activate the selected window. With desktop Computer Use enabled, optionally pass target_id of a window from list_capture_targets (any monitor); otherwise only the existing approved window can be focused. With standing permission, omitting target_id can renew an expired session for the same pinned window, never a different window. If Windows denies activation, the target stays selected and its taskbar button may flash. Ask the user to click it; never redirect input to another window. Observe afterward."
    )]
    async fn computer_focus(&self, Parameters(args): Parameters<crate::computer_use::FocusArgs>) -> CallToolResult {
        let (d,c,p)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone());
        struct CancelFocus(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for CancelFocus{fn drop(&mut self){self.0.store(true,std::sync::atomic::Ordering::Release);}}
        let cancel=CancelFocus(Arc::new(std::sync::atomic::AtomicBool::new(false)));let flag=cancel.0.clone();
        let result=tokio::task::spawn_blocking(move||{
            #[cfg(windows)]
            if let Some(target)=args.target_id.as_deref(){let id=d.computer.select_full_target(&c,&p,Some(target))?;return d.computer.focus_expected(&c,&p,&flag,Some(&id));}
            d.computer.focus(&c,&p,&flag)
        }).await.unwrap_or_else(|_|Err(crate::computer_use::fail("Focus worker failed")));
        if let Err(e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_focus"),None,"computer_focus",if result.is_ok(){"allow"}else{"deny"},result.as_ref().err().map(|e|e.code.as_str()),None,None){return err_result(&e);}
        match result{Ok(receipt)=>ok_structured(&receipt),Err(e)=>err_result(&e)}
    }

    #[tool(
        description = "Submit one bounded input action to the locally approved Windows window. Requires session_id and unused observation_id from computer_observe. Coordinates refer to returned image pixels. Returns an updated screenshot/UI tree when available; if post-observation fails, observe again, never replay input. Keyboard is limited to non-password focus and allowed application keys. Use click_element for a verified coordinate click or invoke_element, set_value, set_checked, select_element, set_expanded when the observation advertises that UI Automation pattern. Do not bypass scope or user consent."
    )]
    async fn computer_action(&self, Parameters(args): Parameters<crate::computer_use::ActionArgs>) -> CallToolResult {
        let label=args.action.label();
        let (d,c,p,provider)=(self.mcp_diagnostics.clone(),self.core.clone(),self.agent_policy.clone(),self.capture_provider.clone());
        struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for CancelOnDrop{fn drop(&mut self){self.0.store(true,std::sync::atomic::Ordering::Release);}}
        let cancel=CancelOnDrop(Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let flag=cancel.0.clone();
        let result=tokio::task::spawn_blocking(move||{
            let id=args.session_id.clone();
            let receipt=d.computer.action(&c,&p,provider.as_ref(),args,&flag)?;
            let observation=if flag.load(std::sync::atomic::Ordering::Acquire){Err(crate::computer_use::fail("Request cancelled after submission"))}else{
                std::thread::sleep(std::time::Duration::from_millis(150));
                d.computer.observe(&c,&p,provider.as_ref(),Some(&id))
            };
            Ok((receipt,observation))
        }).await.unwrap_or_else(|_|Err(crate::computer_use::fail("Input worker failed; inspect state before retrying")));
        if let Err(_e)=lc_core::audit::record_simple(&self.core.db,"mcp",Some("computer_action"),None,"computer_action",
            if result.is_ok(){"allow"}else if result.as_ref().err().is_some_and(|e|matches!(e.code,ErrorCode::ComputerUseDenied|ErrorCode::AccessPaused)){"deny"}else{"error"},result.as_ref().err().map(|e|e.code.as_str()),None,Some(serde_json::json!({"action":label}))){return err_result(&crate::computer_use::fail("Outcome audit failed; input may already have occurred. Observe actual state before any retry."));}
        match result{
            Ok((receipt,Ok((meta,png))))=>CallToolResult::success(vec![ContentBlock::image(png,"image/png"),ContentBlock::text(serde_json::json!({"receipt":receipt,"observation":meta,"next_step":"Verify actual UI outcome before choosing the next action."}).to_string())]),
            Ok((receipt,Err(error)))=>ok_structured(&serde_json::json!({"receipt":receipt,"observation_error":error.code.as_str(),"next_step":"Action completed or was already satisfied; do not replay. Call computer_observe to inspect state."})),
            Err(e)=>err_result(&e)
        }
    }

    #[tool(
        description = "List screen-capture targets allowed by the live agent policy. Requires explicit screen-capture enablement; Pause always wins. When capture scope is windows_only, full displays are omitted.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<Vec<CaptureTarget>>()
    )]
    fn list_capture_targets(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        let snapshot = self.agent_policy.snapshot();
        let audited: Result<Vec<CaptureTarget>, CoreError> = (|| {
            if self.core.pause.is_paused() {
                return Err(CoreError::new(
                    ErrorCode::AccessPaused,
                    "access is paused by the user",
                ));
            }
            if !snapshot.screen_capture_enabled {
                return Err(CoreError::new(
                    ErrorCode::ScreenCaptureDisabled,
                    "screen capture is disabled by the user",
                ));
            }
            let targets = self.capture_provider.list_targets()?;
            Ok(filter_targets_for_scope(targets, snapshot.capture_scope))
        })();
        let decision = match &audited {
            Ok(_) => "allow",
            Err(e)
                if matches!(
                    e.code,
                    ErrorCode::AccessPaused | ErrorCode::ScreenCaptureDisabled
                ) =>
            {
                "deny"
            }
            Err(_) => "error",
        };
        let detail = audited.as_ref().ok().map(|targets| {
            serde_json::json!({
                "count": targets.len(),
                "capture_scope": snapshot.capture_scope,
            })
        });
        if let Err(e) = lc_core::audit::record_simple(
            &self.core.db,
            "mcp",
            Some("list_capture_targets"),
            None,
            "list_capture_targets",
            decision,
            audited.as_ref().err().map(|e| e.code.as_str()),
            None,
            detail,
        ) {
            return err_result(&e);
        }
        match audited {
            Ok(targets) => ok_structured(&targets),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Capture one PNG frame from a target returned by list_capture_targets. Requires explicit screen-capture enablement; Pause always wins. Returns an MCP image block plus dimensions, encoded byte count, and SHA-256 metadata. Never use execution tools to bypass a disabled capture capability.",
        annotations(read_only_hint = true)
    )]
    fn capture_screen(&self, Parameters(a): Parameters<CaptureScreenArgs>) -> CallToolResult {
        let snapshot = self.agent_policy.snapshot();
        let captured: Result<CapturedImage, CoreError> = (|| {
            if self.core.pause.is_paused() {
                return Err(CoreError::new(
                    ErrorCode::AccessPaused,
                    "access is paused by the user",
                ));
            }
            if !snapshot.screen_capture_enabled {
                return Err(CoreError::new(
                    ErrorCode::ScreenCaptureDisabled,
                    "screen capture is disabled by the user",
                ));
            }

            let allowed_targets = filter_targets_for_scope(
                self.capture_provider.list_targets()?,
                snapshot.capture_scope,
            );
            if !allowed_targets
                .iter()
                .any(|target| target.id == a.target_id)
            {
                return Err(CoreError::new(
                    ErrorCode::CaptureTargetNotFound,
                    format!(
                        "capture target '{}' is not available in the current scope",
                        a.target_id
                    ),
                ));
            }
            self.capture_provider.capture(&a.target_id, a.max_edge)
        })();

        let decision = match &captured {
            Ok(_) => "allow",
            Err(e)
                if matches!(
                    e.code,
                    ErrorCode::AccessPaused | ErrorCode::ScreenCaptureDisabled
                ) =>
            {
                "deny"
            }
            Err(_) => "error",
        };
        let detail = match &captured {
            Ok(image) => Some(serde_json::json!({
                "target_id": image.target.id,
                "target_kind": image.target.kind,
                "original_width": image.original_width,
                "original_height": image.original_height,
                "returned_width": image.returned_width,
                "returned_height": image.returned_height,
                "encoded_bytes": image.png_bytes.len(),
                "sha256": lc_core::ops::sha256_hex(&image.png_bytes),
            })),
            Err(_) => Some(serde_json::json!({ "target_id": a.target_id })),
        };
        if let Err(e) = lc_core::audit::record_simple(
            &self.core.db,
            "mcp",
            Some("capture_screen"),
            None,
            "capture_screen",
            decision,
            captured.as_ref().err().map(|e| e.code.as_str()),
            None,
            detail,
        ) {
            return err_result(&e);
        }

        match captured {
            Ok(image) => {
                let sha256 = lc_core::ops::sha256_hex(&image.png_bytes);
                let metadata = CaptureMetadataOutput {
                    target_id: image.target.id.clone(),
                    target_kind: image.target.kind,
                    name: image.target.name.clone(),
                    application: image.target.application.clone(),
                    original_width: image.original_width,
                    original_height: image.original_height,
                    returned_width: image.returned_width,
                    returned_height: image.returned_height,
                    encoded_bytes: image.png_bytes.len(),
                    sha256,
                };
                let encoded = base64::engine::general_purpose::STANDARD.encode(&image.png_bytes);
                CallToolResult::success(vec![
                    ContentBlock::image(encoded, "image/png"),
                    ContentBlock::text(serde_json::to_string_pretty(&metadata).unwrap_or_default()),
                ])
            }
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Test whether ChatGPT can render a minimal static MCP UI resource. Does not capture the screen, access files, or send image data. Use to diagnose screenshot widget loading.",
        annotations(read_only_hint = true)
    )]
    fn test_screenshot_viewer(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        let paused = self.core.pause.is_paused();
        let error = paused.then(|| CoreError::new(ErrorCode::AccessPaused, "access is paused by the user"));
        if let Err(e) = lc_core::audit::record_simple(
            &self.core.db, "mcp", Some("test_screenshot_viewer"), None,
            "test_screenshot_viewer", if paused {"deny"} else {"allow"},
            error.as_ref().map(|e| e.code.as_str()), None, None,
        ) { return err_result(&e); }
        if let Some(e) = error { return err_result(&e); }
        CallToolResult::success(vec![ContentBlock::text("UI probe returned. Only the user can confirm whether the card displays UI probe loaded and MCP Apps bridge connected.")])
    }

    #[tool(
        description = "Discover user-approved workspaces and their Read/Write/Execute permissions. Call this first when workspace_id is not already known, then reuse the returned id for later tools. If access is paused, stop and report the user-controlled blocker.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<Vec<WorkspaceSummary>>()
    )]
    fn list_workspaces(&self, Parameters(_): Parameters<EmptyArgs>) -> CallToolResult {
        // The pause kill switch applies to metadata tools too; like every
        // tool call this writes exactly one audit row (fail-closed).
        let audited: Result<Vec<WorkspaceSummary>, CoreError> = (|| {
            if self.core.pause.is_paused() {
                return Err(CoreError::new(
                    ErrorCode::AccessPaused,
                    "access is paused by the user",
                ));
            }
            let rows = lc_core::workspace_repo::list_workspaces(&self.core.db)?;
            Ok(rows.iter().map(summary_of).collect())
        })();
        let unrestricted = self.core.unrestricted.get();
        let detail = Some(serde_json::json!({
            "count": audited.as_ref().map(|v| v.len()).unwrap_or(0),
            "unrestricted": unrestricted,
        }));
        let decision = match &audited {
            Ok(_) => "allow",
            Err(e) if e.code == ErrorCode::AccessPaused => "deny",
            Err(_) => "error",
        };
        if let Err(e) = lc_core::audit::record_simple(
            &self.core.db,
            "mcp",
            Some("list_workspaces"),
            None,
            "list_workspaces",
            decision,
            audited.as_ref().err().map(|e| e.code.as_str()),
            None,
            detail,
        ) {
            // Fail-closed: an unrecordable call is a failed call.
            return err_result(&e);
        }
        match audited {
            Ok(summaries) => ok_structured(&summaries),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Inspect directory structure inside an approved workspace. Use this when the relevant subtree is known; prefer non-recursive or focused listings before broad recursive scans.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<lc_core::ops::list_dir::ListDirResult>()
    )]
    fn list_directory(&self, Parameters(a): Parameters<ListDirArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "list_directory",
            &a.workspace_id,
            false,
            Some(&a.path),
            Some(serde_json::json!({ "recursive": a.recursive })),
            |_, root| lc_core::ops::list_dir::list_dir(&self.core, root, &a.path, a.recursive),
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Locate files by glob pattern inside an approved workspace. Use this before opening many files when names/extensions can narrow the relevant set.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<lc_core::ops::find_files::FindResult>()
    )]
    fn find_files(&self, Parameters(a): Parameters<FindArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "find_files",
            &a.workspace_id,
            false,
            None,
            Some(serde_json::json!({ "pattern": &a.pattern })),
            |_, root| lc_core::ops::find_files::find_files(&self.core, root, &a.pattern),
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Search literal text or regex across an approved workspace. Prefer this before reading many files when symbols, errors, strings, or references can identify the relevant code; then read only the matching files.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<lc_core::ops::search_text::SearchResult>()
    )]
    fn search_text(&self, Parameters(a): Parameters<SearchArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "search_text",
            &a.workspace_id,
            false,
            a.path_prefix.as_deref(),
            Some(serde_json::json!({ "regex": a.is_regex, "case_sensitive": a.case_sensitive })),
            |_, root| {
                lc_core::ops::search_text::search_text(
                    &self.core,
                    root,
                    &a.query,
                    a.path_prefix.as_deref(),
                    a.case_sensitive,
                    a.is_regex,
                    a.max_results,
                )
            },
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Read a targeted file window and return its sha256 revision. Read an existing file before apply_patch and use the latest returned revision as base_revision; re-read after external/stale changes.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<lc_core::ops::read_file::ReadResult>()
    )]
    fn read_file(&self, Parameters(a): Parameters<ReadArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "read_file",
            &a.workspace_id,
            false,
            Some(&a.path),
            None,
            |_, root| {
                lc_core::ops::read_file::read_file(
                    &self.core,
                    root,
                    &a.path,
                    a.offset_line,
                    a.max_lines,
                )
            },
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Read up to 8 targeted files in one call, with per-file results and revisions. Use this for a small independent batch after search/listing has narrowed the relevant files; avoid broad repository dumps.",
        annotations(read_only_hint = true),
        output_schema = schema_for_output::<Vec<lc_core::ops::read_file::FileResult>>()
    )]
    fn read_files(&self, Parameters(a): Parameters<ReadManyArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "read_files",
            &a.workspace_id,
            false,
            None,
            Some(serde_json::json!({ "file_count": a.paths.len() })),
            |_, root| lc_core::ops::read_file::read_files(&self.core, root, &a.paths),
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Create a genuinely new file inside the workspace; this fails if the path already exists. For an existing file, read it and use apply_patch instead of recreating or overwriting it.",
        annotations(read_only_hint = false),
        output_schema = schema_for_output::<lc_core::ops::write_file::CreateResult>()
    )]
    fn create_file(&self, Parameters(a): Parameters<CreateArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "create_file",
            &a.workspace_id,
            true,
            Some(&a.path),
            Some(serde_json::json!({ "bytes": a.content.len() })),
            |_, root| lc_core::ops::write_file::create_file(&self.core, root, &a.path, &a.content),
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Patch an existing file by replacing one unique old_string. Requires base_revision from the latest read_file/read_files result. On FILE_CHANGED_SINCE_READ, re-read the file, recompute the patch against the new content, and retry only if still valid.",
        annotations(read_only_hint = false),
        output_schema = schema_for_output::<lc_core::ops::write_file::PatchResult>()
    )]
    fn apply_patch(&self, Parameters(a): Parameters<PatchArgs>) -> CallToolResult {
        match lc_core::pipeline::run_tool_audited_with_context(
            &self.core,
            "apply_patch",
            &a.workspace_id,
            true,
            Some(&a.path),
            None,
            |_, root| {
                lc_core::ops::write_file::apply_patch(
                    &self.core,
                    root,
                    &lc_core::ops::write_file::PatchArgs {
                        rel: a.path.clone(),
                        old_string: a.old_string.clone(),
                        new_string: a.new_string.clone(),
                        base_revision: a.base_revision.clone(),
                    },
                )
            },
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Run an approved developer command (git, cargo, npm, node, python, ...) inside the workspace. Use this to inspect project state and verify changes with targeted tests/build/lint commands. Requires Execute permission; pass a bare approved program name, never a path or shell command string.",
        annotations(read_only_hint = false),
        output_schema = schema_for_output::<ExecutionOutput>()
    )]
    async fn run_command(&self, Parameters(a): Parameters<RunCommandArgs>) -> CallToolResult {
        let Some(permit)=self.mcp_diagnostics.tasks.try_reserve_worker() else {
            return self.execution_busy("run_command",&a.workspace_id);
        };
        let server=self.clone();
        match tokio::task::spawn_blocking(move||{let _permit=permit;server.run_command_sync(a)}).await {
            Ok(result)=>result,
            Err(_)=>err_result(&CoreError::new(ErrorCode::ExecutionFailed,"Command worker failed")),
        }
    }

    // Reject overload before allocating a blocking worker. Preserve the same
    // authorization/audit path (including Pause and unknown workspace errors).
    fn execution_busy(&self,tool:&str,workspace:&str)->CallToolResult{
        match lc_core::pipeline::run_tool_with_capability::<()>(&self.core,tool,workspace,RequiredCapability::Execute,None,None,|_,_|Err(CoreError::new(ErrorCode::ExecutionBusy,"Four command workers are already admitted; try again after one finishes"))){
            Err(error)=>err_result(&error),
            Ok(())=>err_result(&CoreError::new(ErrorCode::ExecutionBusy,"Execution capacity reached")),
        }
    }

    fn run_command_sync(&self, a:RunCommandArgs) -> CallToolResult {
        let detail_ctx = serde_json::json!({ "program": &a.program });
        match lc_core::pipeline::run_tool_with_policy_snapshot(
            &self.core,
            "run_command",
            &a.workspace_id,
            RequiredCapability::Execute,
            None,
            Some(detail_ctx),
            |ws, root, unrestricted| {
                // Note: powershell/pwsh are not on the approved-command list,
                // so the policy layer already rejects them — the only path to
                // PowerShell is run_powershell below.
                let req = crate::execution::policy::RunCommandRequest {
                    program: a.program.clone(),
                    args: a.args.clone(),
                    cwd: a.cwd.clone(),
                    timeout_ms: a.timeout_ms,
                    unrestricted,
                };
                let tag=self.mcp_diagnostics.tasks.fingerprint((&a.program,&a.args,&a.cwd,a.timeout_ms,req.unrestricted));
                let mut task=self.mcp_diagnostics.tasks.begin_tagged("run_command",&ws.id,Some(tag)).ok_or_else(||CoreError::new(ErrorCode::ExecutionBusy,"Four commands are already active; try again after one finishes"))?;
                let result=match crate::execution::runner::run_command_controlled(root,req,Some(&task)){
                    Ok(result)=>result,
                    Err(error)=>{task.complete(if error.code=="COMMAND_CANCELLED"{"cancelled"}else{"failed"});return Err(execution_error(error));}
                };
                task.complete(if result.cancelled {"cancelled"}else if result.timed_out {"timeout"}else if result.exit_code==Some(0) {"success"}else{"failed"});
                if result.cancelled {return Err(CoreError::new(ErrorCode::CommandCancelled,"Command cancelled by the desktop user"));}
                let audited = Audited::new(ExecutionOutput {
                    exit_code: result.exit_code,
                    stdout: result.stdout,
                    stderr: result.stderr,
                    timed_out: result.timed_out,
                    stdout_truncated: result.stdout_truncated,
                    stderr_truncated: result.stderr_truncated,
                    duration_ms: result.duration_ms,
                })
                .with_detail(serde_json::json!({
                    "program": a.program,
                    "arg_count": a.args.len(),
                    "cwd": a.cwd.as_deref().unwrap_or("."),
                    "exit_code": result.exit_code,
                    "duration_ms": result.duration_ms,
                    "timed_out": result.timed_out,
                    "stdout_truncated": result.stdout_truncated,
                    "stderr_truncated": result.stderr_truncated,
                }));
                Ok(audited)
            },
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }

    #[tool(
        description = "Run a PowerShell script via stdin inside the workspace. Only use when the task genuinely needs PowerShell and run_command cannot express it. Requires FullPowerShell mode (unless the user explicitly enabled unrestricted access); never use this to bypass workspace or execution policy.",
        annotations(read_only_hint = false),
        output_schema = schema_for_output::<ExecutionOutput>()
    )]
    async fn run_powershell(&self, Parameters(a): Parameters<RunPowerShellArgs>) -> CallToolResult {
        let Some(permit)=self.mcp_diagnostics.tasks.try_reserve_worker() else {
            return self.execution_busy("run_powershell",&a.workspace_id);
        };
        let server=self.clone();
        match tokio::task::spawn_blocking(move||{let _permit=permit;server.run_powershell_sync(a)}).await {
            Ok(result)=>result,
            Err(_)=>err_result(&CoreError::new(ErrorCode::ExecutionFailed,"Command worker failed")),
        }
    }

    fn run_powershell_sync(&self, a:RunPowerShellArgs) -> CallToolResult {
        use lc_core::ops::sha256_hex;
        let script_bytes = a.script.as_bytes();
        let script_sha256 = sha256_hex(script_bytes);
        let detail_ctx = serde_json::json!({ "script_bytes": script_bytes.len() });
        match lc_core::pipeline::run_tool_with_policy_snapshot(
            &self.core,
            "run_powershell",
            &a.workspace_id,
            RequiredCapability::Execute,
            None,
            Some(detail_ctx),
            |ws, root, unrestricted| {
                if !unrestricted
                    && ws.execution_mode != lc_core::models::ExecutionMode::FullPowerShell
                {
                    return Err(CoreError::new(
                        ErrorCode::PowershellDisabled,
                        format!("workspace '{}' does not allow full PowerShell", ws.name),
                    ));
                }
                let req = crate::execution::policy::RunPowerShellRequest {
                    script: a.script.clone(),
                    cwd: a.cwd.clone(),
                    timeout_ms: a.timeout_ms,
                    unrestricted,
                };
                let tag=self.mcp_diagnostics.tasks.fingerprint((&a.script,&a.cwd,a.timeout_ms,req.unrestricted));
                let mut task=self.mcp_diagnostics.tasks.begin_tagged("run_powershell",&ws.id,Some(tag)).ok_or_else(||CoreError::new(ErrorCode::ExecutionBusy,"Four commands are already active; try again after one finishes"))?;
                let result=match crate::execution::runner::run_power_shell_controlled(root,req,Some(&task)){
                    Ok(result)=>result,
                    Err(error)=>{task.complete(if error.code=="COMMAND_CANCELLED"{"cancelled"}else{"failed"});return Err(execution_error(error));}
                };
                task.complete(if result.cancelled {"cancelled"}else if result.timed_out {"timeout"}else if result.exit_code==Some(0) {"success"}else{"failed"});
                if result.cancelled {return Err(CoreError::new(ErrorCode::CommandCancelled,"Command cancelled by the desktop user"));}
                Ok(Audited::new(ExecutionOutput {
                    exit_code: result.exit_code,
                    stdout: result.stdout,
                    stderr: result.stderr,
                    timed_out: result.timed_out,
                    stdout_truncated: result.stdout_truncated,
                    stderr_truncated: result.stderr_truncated,
                    duration_ms: result.duration_ms,
                })
                .with_detail(serde_json::json!({
                    "script_bytes": script_bytes.len(),
                    "script_sha256": script_sha256,
                    "cwd": a.cwd.as_deref().unwrap_or("."),
                    "exit_code": result.exit_code,
                    "duration_ms": result.duration_ms,
                    "timed_out": result.timed_out,
                    "stdout_truncated": result.stdout_truncated,
                    "stderr_truncated": result.stderr_truncated,
                })))
            },
        ) {
            Ok(r) => ok_structured(&r),
            Err(e) => err_result(&e),
        }
    }
}

/// The tool schema is static for the lifetime of the process, so modern MCP
/// clients can safely keep a discovered list fresh across adjacent chat turns.
/// Five minutes matches the cache-hint example in SEP-2549 while remaining
/// short enough that a restarted/reconfigured connector refreshes promptly.
const TOOL_LIST_CACHE_TTL_MS: u64 = 5 * 60 * 1000;
const SCREENSHOT_UI_URI: &str = "ui://local-workspace/screenshot-v2.html";
// Allow cached tool descriptors to resolve during the upgrade window.
const SCREENSHOT_UI_LEGACY_URI: &str = "ui://local-workspace/screenshot-v1.html";
const SCREENSHOT_UI_MIME: &str = "text/html;profile=mcp-app";
const UI_PROBE_URI: &str = "ui://local-workspace/ui-probe-v1.html";
const UI_PROBE_HTML: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>MCP UI test</title></head><body><main><h2>UI probe loaded</h2><p>Static resource rendered. No screenshot or external assets.</p><p id="bridge" role="status">Waiting for MCP Apps bridge…</p></main><script>
(() => {
  const host=window.parent;
  const status=document.getElementById('bridge');
  window.addEventListener('message',e=>{
    if(e.source!==host||e.data?.jsonrpc!=='2.0')return;
    if(e.data.id===1){
      if(e.data.error){status.textContent='Host rejected initialization';return;}
      if(e.data.result){
        status.textContent='MCP Apps bridge connected';
        host.postMessage({jsonrpc:'2.0',method:'ui/notifications/initialized'},'*');
        host.postMessage({jsonrpc:'2.0',method:'ui/notifications/size-changed',params:{width:document.documentElement.clientWidth,height:Math.ceil(document.body.getBoundingClientRect().height)+16}},'*');
      }
    }
  });
  if(host!==window)host.postMessage({jsonrpc:'2.0',id:1,method:'ui/initialize',params:{protocolVersion:'2026-01-26',appInfo:{name:'MCP UI probe',version:'1.0.0'},appCapabilities:{availableDisplayModes:['inline']}}},'*');
})();
</script></body></html>"#;

fn widget_resource_meta(description: &str) -> rmcp::model::MetaObject {
    rmcp::model::MetaObject(
        serde_json::json!({
            "ui": { "prefersBorder": true, "csp": { "connectDomains": [], "resourceDomains": [] } },
            "openai/widgetPrefersBorder": true,
            "openai/widgetCSP": { "connect_domains": [], "resource_domains": [] },
            "openai/widgetDescription": description,
            "openai/ui": { "availableDisplayModes": ["inline"] }
        })
        .as_object()
        .expect("static metadata")
        .clone(),
    )
}

#[tool_handler]
#[prompt_handler(router = self.prompt_router)]
impl ServerHandler for WorkspaceServer {
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        self.mcp_diagnostics
            .record_tool_call(self.handler_instance_id, request.name.as_ref());
        let router = Self::cached_tool_router();
        if !self.mcp_diagnostics.usage.is_enabled() {
            let context = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
            return router.call(context).await;
        }
        let known_tool = router.has_route(request.name.as_ref());
        let tool = if known_tool { request.name.to_string() } else { "(unknown tool)".into() };
        // Workspace IDs are validated before storing; unknown or arbitrary
        // arguments must never become persisted analytics labels.
        let workspace = if known_tool {
            request.arguments.as_ref().and_then(|a| a.get("workspace_id"))
                .and_then(|v| v.as_str())
                .filter(|id| id.len() == 36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'))
                .and_then(|id| lc_core::workspace_repo::get_workspace(&self.core.db, id).ok())
                .map(|ws| ws.id).unwrap_or_default()
        } else { String::new() };
        let execution_tool=matches!(tool.as_str(),"run_command"|"run_powershell");
        let guard = self.mcp_diagnostics.usage.begin(tool, workspace, crate::usage::Payload::measure(&request));
        let context = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        let result = router.call(context).await;
        use rmcp::model::CallToolResponse;
        let (outcome, payload) = match &result {
            Ok(CallToolResponse::Complete(value)) => {
                let outcome = if value.is_error == Some(true) {
                    let code = value.content.first().and_then(|c| c.as_text())
                        .filter(|c| c.text.len() <= 8192)
                        .and_then(|c| serde_json::from_str::<serde_json::Value>(&c.text).ok())
                        .and_then(|v| v.get("code").and_then(|c| c.as_str()).map(str::to_owned));
                    match code.as_deref() {
                        Some("EXECUTION_BUSY" | "ACCESS_PAUSED" | "READ_DISABLED" | "WRITE_DISABLED" | "EXECUTE_DISABLED" |
                            "COMMAND_NOT_ALLOWED" | "POWERSHELL_DISABLED" | "PATH_OUTSIDE_WORKSPACE" |
                            "SENSITIVE_FILE_BLOCKED" | "COMPUTER_USE_DENIED" | "SCREEN_CAPTURE_DISABLED" | "BROWSER_AUTOMATION_DISABLED" |
                            "SETTINGS_ELEVATION_REQUIRES_USER" | "BROWSER_UPLOAD_DENIED" | "BROWSER_DOWNLOAD_DENIED") => "blocked",
                        Some("COMMAND_TIMEOUT" | "BROWSER_NAVIGATION_TIMEOUT" | "BROWSER_ACTION_TIMEOUT") => "timeout",
                        Some("COMMAND_CANCELLED") => "cancelled",
                        _ => "failed",
                    }
                } else if execution_tool {
                    crate::execution::tasks::completed_outcome(value.structured_content.as_ref())
                } else { "success" };
                (outcome, crate::usage::Payload::measure(value))
            },
            Ok(CallToolResponse::InputRequired(value)) => ("incomplete", crate::usage::Payload::measure(value)),
            Ok(CallToolResponse::Task(value)) => ("incomplete", crate::usage::Payload::measure(value)),
            Err(error) => ("failed", crate::usage::Payload::measure(error)),
            // Future non-exhaustive rmcp response variants are not falsely
            // reported as completed successful calls.
            Ok(_) => ("incomplete", crate::usage::Payload::default()),
        };
        guard.finish(outcome, payload);
        result
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        let tools = Self::public_tools();
        let protocol_version = context
            .protocol_version()
            .map(|version| format!("{version:?}"));
        self.mcp_diagnostics
            .record_tools_list(self.handler_instance_id, protocol_version, tools);
        let supports_cache_hints = context
            .protocol_version()
            .is_some_and(|version| version >= rmcp::model::ProtocolVersion::V_2026_07_28);
        Ok(rmcp::model::ListToolsResult {
            result_type: Some(rmcp::model::ResultType::COMPLETE),
            tools: tools.to_vec(),
            meta: None,
            next_cursor: None,
            ttl_ms: supports_cache_hints.then_some(TOOL_LIST_CACHE_TTL_MS),
            cache_scope: supports_cache_hints.then_some(rmcp::model::CacheScope::Public),
        })
    }

    async fn on_initialized(&self, context: rmcp::service::NotificationContext<rmcp::RoleServer>) {
        // NotificationContext carries no request meta; the negotiated version
        // lives in the completed-handshake peer info (same fallback that
        // RequestContext::protocol_version uses).
        self.mcp_diagnostics.record_initialized(
            self.handler_instance_id,
            context
                .peer
                .peer_info()
                .map(|info| format!("{:?}", info.protocol_version)),
        );
    }

    async fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<ListResourcesResult, rmcp::ErrorData> {
        self.mcp_diagnostics.record_resources_list(self.handler_instance_id);
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new(SCREENSHOT_UI_URI, "Screenshot viewer")
                .with_mime_type(SCREENSHOT_UI_MIME),
            Resource::new(SCREENSHOT_UI_LEGACY_URI, "Screenshot viewer (cached descriptor compatibility)")
                .with_mime_type(SCREENSHOT_UI_MIME),
            Resource::new(UI_PROBE_URI, "Static screenshot viewer diagnostic")
                .with_mime_type(SCREENSHOT_UI_MIME),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<ReadResourceResponse, rmcp::ErrorData> {
        let html = match request.uri.as_str() {
            SCREENSHOT_UI_URI | SCREENSHOT_UI_LEGACY_URI => Some(include_str!("screenshot_viewer.html")),
            UI_PROBE_URI => Some(UI_PROBE_HTML),
            _ => None,
        };
        self.mcp_diagnostics.record_resource_read(self.handler_instance_id, &request.uri, html.is_some());
        let Some(html) = html else {
            return Err(rmcp::ErrorData::invalid_params("Unknown resource", None));
        };
        if request.uri == UI_PROBE_URI {
            return Ok(ReadResourceResult::new(vec![
                ResourceContents::text(html, request.uri)
                    .with_mime_type(SCREENSHOT_UI_MIME)
                    .with_meta(widget_resource_meta(
                        "Static MCP Apps UI bridge probe. No network requests or images.",
                    )),
            ])
            .into());
        }
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(html, request.uri)
                .with_mime_type(SCREENSHOT_UI_MIME)
                .with_meta(widget_resource_meta(
                    "Displays the screenshot returned by capture_screen with fit and actual-size controls. No network requests.",
                )),
        ])
        .into())
    }

    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_prompts()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_instructions(crate::agent_skills::AGENT_INSTRUCTIONS)
    }
}

async fn mcp_http_diagnostics(
    State(diagnostics): State<Arc<McpDiagnostics>>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    let started = std::time::Instant::now();
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    let request_session = request
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let response = next.run(request).await;
    let response_session = response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    if path == "/mcp" || path == "/" {
        diagnostics.usage.http(response.status().as_u16(), started.elapsed().as_millis() as u64);
    }
    diagnostics.record_http_request(
        &method,
        &path,
        request_session.as_deref(),
        response_session.as_deref(),
        response.status().as_u16(),
        started.elapsed().as_millis().min(u64::MAX as u128) as u64,
    );
    response
}

/// Assembles the production `/mcp` router: the rmcp service wrapped by the
/// outermost diagnostics recorder (so events show the headers clients
/// actually sent). Public so the integration suite exercises the exact
/// shipped stack.
pub fn mcp_router(
    service: StreamableHttpService<WorkspaceServer, NeverSessionManager>,
    mcp_diagnostics: Arc<McpDiagnostics>,
) -> Router {
    Router::new()
        .nest_service("/mcp", service)
        .layer(middleware::from_fn_with_state(
            mcp_diagnostics,
            mcp_http_diagnostics,
        ))
}

/// Production Streamable HTTP configuration.
///
/// Local Workspaces is stateless at the MCP transport layer: durable state is
/// held in shared Arc-backed services (database, policy, browser service), not
/// in per-protocol-session handlers. `legacy_session_mode = false` routes every
/// POST through rmcp's stateless path (`OneshotTransport` per request) — no
/// `Mcp-Session-Id` is ever minted, so none can go stale. rmcp's
/// `NeverSessionManager` backs this mode and rejects any accidental session
/// operation, expressing the "sessions are never used" invariant in the type.
/// Modern MCP 2026-07-28 requests are stateless in rmcp regardless of this
/// flag; this explicitly gives legacy protocol versions the same lifecycle.
///
/// Root-cause note: the observed ChatGPT "Resource not found: Local_Workspaces"
/// namespace drop happens in ChatGPT's host tool-registry before any request
/// reaches this server, and this stateless configuration does NOT claim to fix
/// it. It removes an independent server vulnerability: rmcp's legacy
/// `LocalSessionManager` evicts idle sessions after 300s, after which every
/// request on the old session id gets a spec-mandated HTTP 404 (reproduced by
/// `default_session_config_evicts_idle_session_with_404` in the integration
/// suite). With sessions gone, that 404 class cannot occur at all.
pub fn streamable_http_config() -> StreamableHttpServerConfig {
    let mut config = StreamableHttpServerConfig::default();
    config.allowed_hosts = vec![]; // public tunnel Host; server itself remains loopback-only
    config.legacy_session_mode = false;
    config
}

/// Bind axum to a free loopback port and serve /mcp. Returns the chosen port.
///
/// rmcp defaults `allowed_hosts` to loopback only (DNS-rebinding defense).
/// Requests arrive through tunnels with the public tunnel hostname in
/// `Host`, so host validation is disabled here — access control stays at
/// the workspace/pipeline layer, and the server still binds loopback only.
pub async fn serve(
    core: Arc<CoreServices>,
    agent_policy: Arc<crate::settings::AgentPolicyState>,
    agent_settings: Arc<crate::settings::AgentSettingsController>,
    browser: Arc<dyn crate::browser::lightpanda::BrowserNativeCaller>,
    mcp_diagnostics: Arc<McpDiagnostics>,
) -> std::io::Result<u16> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let config = streamable_http_config();
    let capture_provider: Arc<dyn ScreenCaptureProvider> = Arc::new(SystemScreenCaptureProvider);
    let diagnostics_for_server = mcp_diagnostics.clone();
    let service = StreamableHttpService::new(
        move || {
            Ok(WorkspaceServer::new_with_diagnostics(
                core.clone(),
                agent_policy.clone(),
                agent_settings.clone(),
                browser.clone(),
                capture_provider.clone(),
                diagnostics_for_server.clone(),
            ))
        },
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let app = mcp_router(service, mcp_diagnostics);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            eprintln!("mcp server error: {e}");
        }
    });
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_registry_preserves_all_routes_and_ui_descriptors() {
        let fresh = WorkspaceServer::tool_router().list_all();
        let cached = WorkspaceServer::public_tools();
        assert_eq!(fresh.len(), cached.len());
        assert!(std::ptr::eq(cached, WorkspaceServer::public_tools()));
        for tool in fresh {
            let advertised = cached.iter().find(|t| t.name == tool.name).unwrap();
            assert_eq!(advertised.input_schema, tool.input_schema);
            assert_eq!(advertised.output_schema, tool.output_schema);
            assert!(WorkspaceServer::cached_tool_router().has_route(tool.name.as_ref()));
        }
        let capture = cached.iter().find(|t|t.name=="capture_screen").unwrap();
        assert_eq!(capture.meta.as_ref().unwrap().0["openai/outputTemplate"], SCREENSHOT_UI_URI);
    }

    /// Regression for the turn-2 namespace drop: Local Workspaces carries all
    /// durable state in shared Arc-backed services, so legacy MCP clients must
    /// not create protocol sessions. A session id adds lifecycle coupling that
    /// can become stale when the host resets/re-initializes between turns.
    #[test]
    fn production_http_config_disables_legacy_sessions() {
        assert!(
            !streamable_http_config().legacy_session_mode,
            "legacy MCP protocol sessions must stay disabled for this stateless server"
        );
    }

    /// Tool discovery is static for the lifetime of this process. Advertising
    /// an immediately-stale list (`ttlMs = 0`) needlessly forces hosts to
    /// refresh their tool registry at chat-turn boundaries. Enforced at
    /// compile time (`const` assertion), so a zero/negative TTL cannot even
    /// build.
    const _: () = assert!(
        TOOL_LIST_CACHE_TTL_MS > 0,
        "tools/list must remain fresh across ordinary adjacent chat turns"
    );

    #[test]
    fn widget_resource_meta_sets_consistent_csp_and_ui_fields() {
        let meta = widget_resource_meta("Test widget");
        assert_eq!(meta.0["ui"]["prefersBorder"], true);
        assert_eq!(meta.0["ui"]["csp"]["connectDomains"], serde_json::json!([]));
        assert_eq!(meta.0["ui"]["csp"]["resourceDomains"], serde_json::json!([]));
        assert_eq!(meta.0["openai/widgetPrefersBorder"], true);
        assert_eq!(meta.0["openai/widgetCSP"]["connect_domains"], serde_json::json!([]));
        assert_eq!(meta.0["openai/widgetCSP"]["resource_domains"], serde_json::json!([]));
        assert_eq!(meta.0["openai/widgetDescription"], "Test widget");
        assert_eq!(
            meta.0["openai/ui"]["availableDisplayModes"],
            serde_json::json!(["inline"])
        );
    }

    #[test]
    fn screenshot_viewer_html_contains_link_bridge_and_invariants() {
        let html = include_str!("screenshot_viewer.html");
        for needle in [
            "id=\"status\"",
            "id=\"link-error\"",
            "id=\"viewer\"",
            "id=\"viewport\"",
            "id=\"screenshot\"",
            "id=\"dimensions\"",
            "id=\"fit\"",
            "id=\"actual\"",
            "toolResponseMetadata",
            "ui/initialize",
            "ui/notifications/tool-result",
            "ui/resource-teardown",
            "ui/open-link",
            "window.openai?.openExternal",
            "validateHttpUrl",
            "data-open-url",
        ] {
            assert!(
                html.contains(needle),
                "screenshot_viewer.html missing expected symbol/invariant: {needle}"
            );
        }
    }
}
