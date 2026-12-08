//! Ephemeral, desktop-authorized window control. Full Access does not grant this capability.
#[cfg(windows)]
use crate::computer_native as native;
use crate::screen_capture::{
    CaptureGeometry, CaptureTarget, CaptureTargetKind, ScreenCaptureProvider,
    SystemScreenCaptureProvider,
};
use base64::Engine as _;
use lc_core::{
    error::{CoreError, ErrorCode},
    CoreServices,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const SESSION_LIFETIME: Duration = Duration::from_secs(300);
const FRAME_LIFETIME: Duration = Duration::from_secs(60);
const MAX_ACTIONS: u32 = 100;
const MAX_PNG: usize = 3 * 1024 * 1024;
pub(crate) fn fail(message: &str) -> CoreError {
    CoreError::new(ErrorCode::ExecutionFailed, message)
}
fn denied(message: &str) -> CoreError {
    CoreError::new(ErrorCode::ComputerUseDenied, message)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowIdentity {
    pub id: u32,
    pub pid: u32,
    pub thread: u32,
    pub created: u64,
    pub geometry: CaptureGeometry,
}
impl WindowIdentity {
    pub(crate) fn same_window(&self, other: &Self) -> bool {
        self.id == other.id
            && self.pid == other.pid
            && self.thread == other.thread
            && self.created == other.created
    }
    pub(crate) fn target_id(&self) -> String {
        format!("window:{}:v2:{}:{}:{}", self.id, self.pid, self.thread, self.created)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FocusIdentity {
    pub kind: i32,
    pub id: String,
    pub class: String,
    pub bounds: [i32; 4],
    pub runtime_id: Vec<i32>,
    pub provider: (u32, u64),
}
#[derive(Clone, Debug, Serialize)]
pub struct Element {
    pub id: u32,
    pub parent: Option<u32>,
    pub depth: u8,
    pub name: String,
    pub control_type: i32,
    pub role: &'static str,
    pub bounds: Option<[i32; 4]>,
    pub enabled: bool,
    pub visible: bool,
    pub patterns: Vec<&'static str>,
    pub checked: Option<&'static str>,
    pub selected: Option<bool>,
    pub expanded: Option<&'static str>,
    #[serde(skip)]
    pub(crate) automation_id: String,
    #[serde(skip)]
    pub(crate) class_name: String,
    #[serde(skip)]
    pub(crate) runtime_id: Vec<i32>,
    #[serde(skip)]
    pub(crate) provider: Option<(u32,u64)>,
}
#[derive(Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Focus {},
    Move {
        x: u32,
        y: u32,
    },
    Click {
        x: u32,
        y: u32,
        #[serde(default)]
        button: MouseButton,
    },
    DoubleClick {
        x: u32,
        y: u32,
    },
    Drag {
        x: u32,
        y: u32,
        to_x: u32,
        to_y: u32,
    },
    Scroll {
        x: u32,
        y: u32,
        #[serde(default)]
        vertical: i32,
        #[serde(default)]
        horizontal: i32,
    },
    Type {
        text: String,
    },
    Keypress {
        key: String,
    },
    ClickElement {
        element_id: u32,
    },
    InvokeElement {
        element_id: u32,
    },
    SetValue {
        element_id: u32,
        value: String,
    },
    SetChecked {
        element_id: u32,
        checked: bool,
    },
    SelectElement {
        element_id: u32,
    },
    SetExpanded {
        element_id: u32,
        expanded: bool,
    },
}
impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Focus { .. } => "focus",
            Self::Move { .. } => "move",
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::Drag { .. } => "drag",
            Self::Scroll { .. } => "scroll",
            Self::Type { .. } => "type",
            Self::Keypress { .. } => "keypress",
            Self::ClickElement { .. } => "click_element",
            Self::InvokeElement { .. } => "invoke_element",
            Self::SetValue { .. } => "set_value",
            Self::SetChecked { .. } => "set_checked",
            Self::SelectElement { .. } => "select_element",
            Self::SetExpanded { .. } => "set_expanded",
        }
    }
    pub(crate) fn semantic_id(&self) -> Option<u32> {
        match self {
            Self::InvokeElement { element_id }
            | Self::SetValue { element_id, .. }
            | Self::SetChecked { element_id, .. }
            | Self::SelectElement { element_id }
            | Self::SetExpanded { element_id, .. } => Some(*element_id),
            _ => None,
        }
    }
    fn validate(&self) -> Result<(), CoreError> {
        match self {
            Self::SetValue { value, .. }
                if value.encode_utf16().count() > 1024 || value.chars().any(char::is_control) =>
            {
                Err(denied(
                    "Set value accepts up to 1024 UTF-16 units, no control characters",
                ))
            }
            Self::Type { text }
                if text.is_empty()
                    || text.encode_utf16().count() > 128
                    || text.chars().any(char::is_control) =>
            {
                Err(denied(
                    "Type accepts 1–128 UTF-16 units, no control characters",
                ))
            }
            Self::Scroll {
                vertical,
                horizontal,
                ..
            } if !(-5..=5).contains(vertical)
                || !(-5..=5).contains(horizontal)
                || (*vertical == 0 && *horizontal == 0) =>
            {
                Err(denied("Scroll accepts 1–5 wheel notches per axis"))
            }
            Self::Keypress { key }
                if !matches!(
                    key.as_str(),
                    "tab"
                        | "enter"
                        | "escape"
                        | "backspace"
                        | "delete"
                        | "left"
                        | "right"
                        | "up"
                        | "down"
                        | "home"
                        | "end"
                        | "page_up"
                        | "page_down"
                        | "space"
                        | "ctrl+a"
                        | "ctrl+f"
                        | "ctrl+z"
                        | "ctrl+y"
                        | "ctrl+s"
                ) =>
            {
                Err(denied(
                    "Unsupported key; system and clipboard shortcuts are not allowed",
                ))
            }
            _ => Ok(()),
        }
    }
}
#[derive(Deserialize, JsonSchema)]
pub struct ActionArgs {
    pub session_id: String,
    pub observation_id: String,
    pub action: Action,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindElementsArgs {
    pub session_id: String,
    pub observation_id: String,
    pub name: Option<String>,
    pub element_id: Option<u32>,
    pub role: Option<String>,
    pub pattern: Option<String>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitElementArgs {
    pub session_id: String,
    pub name: Option<String>,
    pub role: Option<String>,
    pub pattern: Option<String>,
    #[serde(default = "default_wait_ms")]
    pub timeout_ms: u64,
}
fn default_wait_ms() -> u64 {
    4000
}
impl WaitElementArgs {
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(500..=8000).contains(&self.timeout_ms)
            || !self.name.as_ref().is_some_and(|s| !s.trim().is_empty())
                && !self.role.as_ref().is_some_and(|s| !s.trim().is_empty())
                && !self.pattern.as_ref().is_some_and(|s| !s.trim().is_empty())
        {
            return Err(denied(
                "Wait requires a non-empty name, role or pattern and 500–8000 ms timeout",
            ));
        }
        if self.name.as_ref().is_some_and(|s| s.chars().count() > 160)
            || self.role.as_ref().is_some_and(|s| s.len() > 32)
            || self.pattern.as_ref().is_some_and(|s| s.len() > 32)
        {
            return Err(denied("Wait filter too long"));
        }
        Ok(())
    }
    pub fn matches(&self, element: &Element) -> bool {
        element.visible
            && self
                .name
                .as_ref()
                .is_none_or(|s| element.name.to_lowercase().contains(&s.to_lowercase()))
            && self.role.as_ref().is_none_or(|s| element.role == s)
            && self
                .pattern
                .as_ref()
                .is_none_or(|s| element.patterns.iter().any(|p| *p == s))
    }
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusArgs {
    pub target_id: Option<String>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitWindowArgs {
    pub session_id: String,
    #[serde(default = "default_window_wait")]
    pub timeout_ms: u64,
}
fn default_window_wait() -> u64 { 4000 }
impl WaitWindowArgs {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.session_id.is_empty() || self.session_id.len()>128 || !(500..=8000).contains(&self.timeout_ms) {
            return Err(denied("Expected a current session ID and timeout 500–8000 ms"));
        }
        Ok(())
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LaunchAppArgs {
    pub app_name: String,
}
impl LaunchAppArgs {
    fn validate(&self) -> Result<(), CoreError> {
        if self.app_name.trim() != self.app_name || self.app_name.is_empty() || self.app_name.chars().count() > 160 || self.app_name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':')) {
            return Err(denied("Use an exact installed Start menu application name, not a path or command"));
        }
        Ok(())
    }
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EndSessionArgs {
    pub session_id: String,
}
#[derive(Clone, Serialize)]
pub struct RemoteStatus {
    pub full_enabled: bool,
    pub active: bool,
    pub seconds_remaining: u64,
    pub actions: u32,
    pub observation_ready: bool,
    pub busy: bool,
    pub target_id: Option<String>,
    pub target_foreground: Option<bool>,
    pub target_available: Option<bool>,
    pub session_id: Option<String>,
}
#[derive(Clone, Serialize)]
pub struct Observation {
    pub session_id: String,
    pub observation_id: String,
    pub target_id: String,
    pub width: u32,
    pub height: u32,
    pub geometry: CaptureGeometry,
    pub foreground: bool,
    pub keyboard_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyboard_block_reason: Option<String>,
    pub elements: Vec<Element>,
    pub ui_tree_available: bool,
    pub ui_tree_note: &'static str,
}
#[derive(Clone, Serialize)]
pub struct ActionReceipt {
    pub action: &'static str,
    pub submitted: bool,
    pub already_satisfied: bool,
    pub next_step: &'static str,
}
#[derive(Clone, Serialize)]
pub struct History {
    pub action: &'static str,
    pub outcome: &'static str,
}
#[derive(Clone, Serialize)]
pub struct Status {
    pub full_enabled: bool,
    pub active: bool,
    pub busy: bool,
    pub window_name: Option<String>,
    pub target_id: Option<String>,
    pub session_id: Option<String>,
    pub target_foreground: Option<bool>,
    pub target_available: Option<bool>,
    pub activation_id: Option<String>,
    pub seconds_remaining: u64,
    pub actions: u32,
    pub observation_id: Option<String>,
    pub history: Vec<History>,
}
struct Frame {
    meta: Observation,
    identity: WindowIdentity,
    created: Instant,
    png: String,
    focus: Option<FocusIdentity>,
    scope: crate::settings::CaptureScope,
    layout: Vec<CaptureTarget>,
    consumed: bool,
}
struct Session {
    id: String,
    approved: WindowIdentity,
    name: String,
    expires: Instant,
    actions: u32,
    frame: Option<Frame>,
}
struct Candidate {
    ticket: String,
    identity: WindowIdentity,
    name: String,
    expires: Instant,
}
#[derive(Default)]
struct Inner {
    full_enabled: bool,
    // Keep the selected identity across frame/session expiry; never implicitly
    // follow an unrelated foreground window after a failed activation.
    selected: Option<(WindowIdentity, String)>,
    activation_id: Option<String>,
    session: Option<Session>,
    history: Vec<History>,
    generation: u64,
    candidates: Vec<Candidate>,
}
#[derive(Default)]
pub struct ComputerUse {
    inner: Mutex<Inner>,
    operation: Mutex<()>,
}
fn target_available(w: &WindowIdentity) -> Option<bool> {
    #[cfg(windows)]
    { Some(native::identity_for_focus(w.id).is_ok_and(|current| w.same_window(&current))) }
    #[cfg(not(windows))]
    { let _ = w; None }
}
fn target_foreground(w: &WindowIdentity) -> Option<bool> {
    #[cfg(windows)]
    { Some(native::foreground(w) && native::identity_for_focus(w.id).is_ok_and(|current| w.same_window(&current))) }
    #[cfg(not(windows))]
    { let _ = w; None }
}
fn observation_target(inner: &Inner) -> Option<String> {
    inner.selected.as_ref().map(|(w,_)|w.target_id())
        .or_else(||inner.session.as_ref().map(|s|s.approved.target_id()))
}
fn token() -> String {
    format!("{:032x}", rand::random::<u128>())
}
fn active(s: &Session) -> bool {
    Instant::now() < s.expires && s.actions < MAX_ACTIONS
}
fn allowed(
    core: &CoreServices,
    policy: &crate::settings::AgentPolicyState,
) -> Result<(), CoreError> {
    if core.pause.is_paused() {
        return Err(CoreError::new(ErrorCode::AccessPaused, "Access paused"));
    }
    if !policy.snapshot().screen_capture_enabled {
        return Err(denied(
            "Screen capture is disabled; enable it locally first",
        ));
    }
    Ok(())
}
fn id_from_target(t: &CaptureTarget) -> Result<u32, CoreError> {
    if t.kind != CaptureTargetKind::Window {
        return Err(denied("Only explicit application windows may be approved"));
    }
    t.id.split(':')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| denied("Invalid window identifier"))
}
pub fn normalize_point(
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    w: i32,
    h: i32,
) -> Result<(i32, i32), CoreError> {
    fn axis(v: i32, start: i32, len: i32) -> Result<i32, CoreError> {
        let d = i64::from(v) - i64::from(start);
        if len <= 0 || len > 65536 || d < 0 || d >= i64::from(len) {
            return Err(denied("Point outside supported virtual desktop"));
        }
        Ok(((2 * d + 1) * 65536 / (2 * i64::from(len))) as i32)
    }
    Ok((axis(x, vx, w)?, axis(y, vy, h)?))
}
fn pixel(
    g: &CaptureGeometry,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
) -> Result<(i32, i32), CoreError> {
    if width == 0 || height == 0 || x >= width || y >= height || g.width == 0 || g.height == 0 {
        return Err(denied("Point outside returned screenshot"));
    }
    fn axis(start: i32, len: u32, returned: u32, p: u32) -> Result<i32, CoreError> {
        let offset = ((2 * i128::from(p) + 1) * i128::from(len) / (2 * i128::from(returned)))
            .min(i128::from(len - 1));
        i32::try_from(i128::from(start) + offset).map_err(|_| denied("Point overflow"))
    }
    Ok((
        axis(g.x, g.width, width, x)?,
        axis(g.y, g.height, height, y)?,
    ))
}
// A small localized visual guard tolerates minor pixel noise but rejects significant target changes.
fn region_stable(old: &image::RgbImage, new: &image::RgbImage, x: u32, y: u32) -> bool {
    if old.dimensions() != new.dimensions() || x >= old.width() || y >= old.height() {
        return false;
    }
    let mut changed = 0u64;
    let mut pixels = 0u64;
    for yy in y.saturating_sub(8)..=y.saturating_add(8).min(old.height() - 1) {
        for xx in x.saturating_sub(8)..=x.saturating_add(8).min(old.width() - 1) {
            let a = old.get_pixel(xx, yy);
            let b = new.get_pixel(xx, yy);
            if (0..3).any(|c| a[c].abs_diff(b[c]) > 24) {
                changed += 1;
            }
            pixels += 1;
        }
    }
    changed * 100 <= pixels * 12
}
fn points(frame: &Observation, action: &Action) -> Result<Vec<(i32, i32)>, CoreError> {
    let p = |x, y| pixel(&frame.geometry, frame.width, frame.height, x, y);
    match action {
        Action::Move { x, y }
        | Action::Click { x, y, .. }
        | Action::DoubleClick { x, y }
        | Action::Scroll { x, y, .. } => Ok(vec![p(*x, *y)?]),
        Action::Drag { x, y, to_x, to_y } => Ok(vec![p(*x, *y)?, p(*to_x, *to_y)?]),
        Action::ClickElement { element_id }
        | Action::InvokeElement { element_id }
        | Action::SetValue { element_id, .. }
        | Action::SetChecked { element_id, .. }
        | Action::SelectElement { element_id }
        | Action::SetExpanded { element_id, .. } => {
            let e = frame
                .elements
                .iter()
                .find(|e| e.id == *element_id && e.enabled && e.visible)
                .ok_or_else(|| denied("Element unavailable or not actionable"))?;
            let [l, t, r, b] = e
                .bounds
                .ok_or_else(|| denied("Element has no screen bounds"))?;
            let g = &frame.geometry;
            // Require the complete element to lie inside the approved frame.
            if r <= l
                || b <= t
                || l < g.x
                || t < g.y
                || i64::from(r) > i64::from(g.x) + i64::from(g.width)
                || i64::from(b) > i64::from(g.y) + i64::from(g.height)
            {
                return Err(denied("Element bounds outside approved window"));
            }
            Ok(vec![(
                ((i64::from(l) + i64::from(r) - 1) / 2) as i32,
                ((i64::from(t) + i64::from(b) - 1) / 2) as i32,
            )])
        }
        _ => Ok(vec![]),
    }
}
impl ComputerUse {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn operation(&self) -> Result<std::sync::MutexGuard<'_, ()>, CoreError> {
        self.operation
            .try_lock()
            .map_err(|_| denied("Computer Use is busy; wait for current operation"))
    }
    fn record(inner: &mut Inner, action: &'static str, outcome: &'static str) {
        inner.history.push(History { action, outcome });
        if inner.history.len() > 20 {
            inner.history.remove(0);
        }
    }
    pub fn remote_status(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
    ) -> Result<RemoteStatus, CoreError> {
        allowed(core, policy)?;
        let busy = self.operation.try_lock().is_err();
        self.expire();
        let inner = self.lock();
        let a = inner.session.as_ref();
        let foreground = inner.selected.as_ref().map(|(w,_)|w).or_else(||a.map(|s|&s.approved)).and_then(target_foreground);
        Ok(RemoteStatus {
            full_enabled: inner.full_enabled,
            active: a.is_some(),
            seconds_remaining: a
                .map(|a| {
                    a.expires
                        .saturating_duration_since(Instant::now())
                        .as_secs()
                })
                .unwrap_or(0),
            actions: a.map(|a| a.actions).unwrap_or(0),
            observation_ready: foreground == Some(true) && a
                .and_then(|a| a.frame.as_ref())
                .is_some_and(|f| !f.consumed && f.created.elapsed() < FRAME_LIFETIME),
            busy,
            target_id: observation_target(&inner),
            target_foreground: foreground,
            target_available: inner.selected.as_ref().map(|(w,_)|w).or_else(||a.map(|s|&s.approved)).and_then(target_available),
            session_id: a.map(|s|s.id.clone()),
        })
    }
    pub fn window_wait_status(&self, core:&CoreServices, policy:&crate::settings::AgentPolicyState, session_id:&str) -> Result<RemoteStatus,CoreError> {
        let status=self.remote_status(core,policy)?;
        if !status.active || status.session_id.as_deref()!=Some(session_id) {
            return Err(denied("Selected session changed or expired; inspect status before continuing"));
        }
        Ok(status)
    }
    pub fn find_elements(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
        args: FindElementsArgs,
    ) -> Result<Vec<Element>, CoreError> {
        allowed(core, policy)?;
        if args.name.as_ref().is_some_and(|s| s.chars().count() > 160)
            || args.role.as_ref().is_some_and(|s| s.len() > 32)
            || args.pattern.as_ref().is_some_and(|s| s.len() > 32)
        {
            return Err(denied("Search filter too long"));
        }
        let _operation = self.operation()?;
        let inner = self.lock();
        let frame = inner
            .session
            .as_ref()
            .filter(|a| a.id == args.session_id && active(a))
            .and_then(|a| a.frame.as_ref())
            .filter(|f| {
                f.meta.observation_id == args.observation_id
                    && !f.consumed
                    && f.created.elapsed() < FRAME_LIFETIME
            })
            .ok_or_else(|| denied("No current observation; observe again"))?;
        #[cfg(windows)]
        {
            let _dpi = native::DpiGuard::enter()?;
            if native::identity(frame.identity.id)? != frame.identity
                || !native::foreground(&frame.identity)
                || policy.snapshot().capture_scope != frame.scope
                || crate::screen_capture::display_layout()? != frame.layout
            {
                return Err(denied("Window changed; observe again"));
            }
        }
        let needle = args.name.as_ref().map(|s| s.to_lowercase());
        Ok(frame
            .meta
            .elements
            .iter()
            .filter(|e| {
                e.visible
                    && args.element_id.is_none_or(|id| id == e.id)
                    && needle
                        .as_ref()
                        .is_none_or(|n| e.name.to_lowercase().contains(n))
                    && args.role.as_ref().is_none_or(|r| e.role == r)
                    && args
                        .pattern
                        .as_ref()
                        .is_none_or(|p| e.patterns.iter().any(|v| *v == p))
            })
            .cloned()
            .collect())
    }
    pub fn end_session(&self, args: EndSessionArgs) -> Result<(), CoreError> {
        let mut inner = self.lock();
        if !inner
            .session
            .as_ref()
            .is_some_and(|a| a.id == args.session_id)
        {
            return Err(denied("Session not found"));
        }
        inner.generation = inner.generation.wrapping_add(1);
        inner.candidates.clear();
        inner.session = None;
        inner.selected = None;
        inner.activation_id = None;
        Self::record(&mut inner, "session", "ended by agent");
        Ok(())
    }
    #[cfg(windows)]
    pub fn list_apps(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState) -> Result<Vec<String>, CoreError> {
        allowed(core, policy)?;
        let _gate = self.operation()?;
        let generation = {
            let inner = self.lock();
            if !inner.full_enabled { return Err(denied("Enable Computer Use locally first")); }
            inner.generation
        };
        let apps = native::installed_apps();
        let inner = self.lock();
        allowed(core, policy)?;
        if !inner.full_enabled || inner.generation != generation { return Err(denied("Computer Use stopped")); }
        Ok(apps.into_iter().map(|(name,_)| name).collect())
    }
    #[cfg(not(windows))]
    pub fn list_apps(&self, _: &CoreServices, _: &crate::settings::AgentPolicyState) -> Result<Vec<String>, CoreError> { Err(denied("Windows only")) }

    #[cfg(windows)]
    pub fn launch_app(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, args: LaunchAppArgs, cancel: &std::sync::atomic::AtomicBool) -> Result<ActionReceipt, CoreError> {
        allowed(core, policy)?;
        args.validate()?;
        let _gate = self.operation()?;
        let generation = {
            let inner = self.lock();
            if !inner.full_enabled { return Err(denied("Enable Computer Use locally first")); }
            inner.generation
        };
        let path = native::resolve_app(&args.app_name)?;
        lc_core::audit::record_simple(&core.db, "mcp", Some("computer_launch_app"), None, "computer_launch_intent", "allow", None, None, None)?;
        {
            let mut inner = self.lock();
            allowed(core, policy)?;
            if !inner.full_enabled || inner.generation != generation || cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(denied("Launch cancelled"));
            }
            // Invalidate any old target/frame before asking the shell to launch.
            inner.session = None;
            inner.selected = None;
            inner.activation_id = None;
            inner.generation = inner.generation.wrapping_add(1);
            Self::record(&mut inner, "launch_app", "admitted");
        }
        // Shell execution can block; an admitted launch may finish after Stop.
        native::launch_app(&path)?;
        Ok(ActionReceipt { action: "launch_app", submitted: true, already_satisfied: false, next_step: "List capture targets and observe the new window; Windows may require manual activation. Do not blindly relaunch." })
    }
    #[cfg(not(windows))]
    pub fn launch_app(&self, _: &CoreServices, _: &crate::settings::AgentPolicyState, _: LaunchAppArgs, _: &std::sync::atomic::AtomicBool) -> Result<ActionReceipt, CoreError> { Err(denied("Windows only")) }

    // Standing authorization is granted only by the desktop settings IPC.
    // The MCP surface can choose targets, never enable this permission.
    pub fn enable_full(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, generation: u64) -> Result<Status, CoreError> {
        allowed(core, policy)?;
        let _gate = self.operation()?;
        lc_core::audit::record_simple(&core.db, "ui", None, None, "computer_full_enable", "allow", None, None, None)?;
        {
            let mut inner = self.lock();
            allowed(core, policy)?;
            if inner.generation != generation {
                return Err(denied("Enable cancelled"));
            }
            inner.full_enabled = true;
            inner.session = None;
            inner.selected = None;
            inner.activation_id = None;
            inner.generation = inner.generation.wrapping_add(1);
            inner.candidates.clear();
            Self::record(&mut inner, "computer_use", "enabled locally");
        }
        Ok(self.status())
    }
    #[cfg(windows)]
    pub fn select_full_target(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, target: Option<&str>) -> Result<String, CoreError> {
        self.select_full_target_checked(core, policy, target, None)
    }
    #[cfg(windows)]
    fn select_full_target_checked(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, target: Option<&str>, expected: Option<(u64, Option<&str>)>) -> Result<String, CoreError> {
        allowed(core, policy)?;
        let _gate = self.operation()?;
        let _dpi = native::DpiGuard::enter()?;
        let generation = {
            let inner = self.lock();
            if !inner.full_enabled {
                return Err(denied("Enable Computer Use in desktop Settings first"));
            }
            if let Some((generation, pinned)) = expected {
                if inner.generation != generation || observation_target(&inner).as_deref() != pinned {
                    return Err(denied("Computer Use target changed; inspect status before retry"));
                }
            }
            inner.generation
        };
        let id = if let Some(target) = target {
            let candidate = SystemScreenCaptureProvider.list_targets()?.into_iter()
                .find(|t| t.id == target)
                .ok_or_else(|| denied("Target changed; list capture targets again"))?;
            let identity = native::identity_for_focus(id_from_target(&candidate)?)?;
            if identity.target_id() != target {
                return Err(denied("Window identity changed; list capture targets again"));
            }
            identity
        } else {
            native::foreground_identity()?
        };
        let name = SystemScreenCaptureProvider.list_targets()?.into_iter()
            .find(|t| t.id == id.target_id())
            .map(|t| t.name)
            .ok_or_else(|| denied("Target no longer visible"))?;
        let mut inner = self.lock();
        allowed(core, policy)?;
        if !inner.full_enabled || inner.generation != generation {
            return Err(denied("Computer Use stopped"));
        }
        if !inner.selected.as_ref().is_some_and(|(w,_)|w.same_window(&id)) || inner.activation_id.is_none() {
            inner.activation_id = Some(token());
            inner.generation = inner.generation.wrapping_add(1);
        }
        inner.selected = Some((id.clone(), name.clone()));
        if let Some(s) = inner.session.as_ref().filter(|s| active(s) && s.approved.same_window(&id)) {
            return Ok(s.id.clone());
        }
        let session_id = token();
        inner.session = Some(Session {
            id: session_id.clone(), approved: id, name,
            expires: Instant::now() + SESSION_LIFETIME, actions: 0, frame: None,
        });
        Self::record(&mut inner, "target", "selected");
        Ok(session_id)
    }
    #[cfg(not(windows))]
    pub fn select_full_target(&self, _: &CoreServices, _: &crate::settings::AgentPolicyState, _: Option<&str>) -> Result<String, CoreError> {
        Err(denied("Windows only"))
    }
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }
    pub fn expire(&self) {
        let mut s = self.lock();
        if s.session.as_ref().is_some_and(|s| !active(s)) {
            s.session = None;
            Self::record(&mut s, "session", "expired");
        }
    }
    pub fn stop(&self) {
        let mut s = self.lock();
        s.full_enabled = false;
        s.selected = None;
        s.activation_id = None;
        s.generation = s.generation.wrapping_add(1);
        s.candidates.clear();
        if s.session.take().is_some() {
            Self::record(&mut s, "session", "stopped");
        }
    }
    pub fn status(&self) -> Status {
        let busy = self.operation.try_lock().is_err();
        let mut s = self.lock();
        if s.session.as_ref().is_some_and(|s| !active(s)) {
            s.session = None;
            Self::record(&mut s, "session", "expired");
        }
        let a = s.session.as_ref();
        Status {
            full_enabled: s.full_enabled,
            active: a.is_some(),
            busy,
            window_name: a.map(|s| s.name.clone()).or_else(||s.selected.as_ref().map(|(_,name)|name.clone())),
            target_id: observation_target(&s),
            session_id: a.map(|s|s.id.clone()),
            target_foreground: s.selected.as_ref().map(|(w,_)|w).or_else(||a.map(|s|&s.approved)).and_then(target_foreground),
            target_available: s.selected.as_ref().map(|(w,_)|w).or_else(||a.map(|s|&s.approved)).and_then(target_available),
            activation_id: if s.full_enabled {s.activation_id.clone()} else {a.map(|s|s.id.clone())},
            seconds_remaining: a
                .map(|s| {
                    s.expires
                        .saturating_duration_since(Instant::now())
                        .as_secs()
                })
                .unwrap_or(0),
            actions: a.map(|s| s.actions).unwrap_or(0),
            observation_id: a.and_then(|s| s.frame.as_ref().map(|f| f.meta.observation_id.clone())),
            history: s.history.clone(),
        }
    }
    pub fn preview(&self, observation_id: &str) -> Option<String> {
        let s = self.lock();
        s.session
            .as_ref()
            .filter(|s| active(s))
            .and_then(|s| s.frame.as_ref())
            .filter(|f| f.meta.observation_id == observation_id)
            .map(|f| f.png.clone())
    }
    #[cfg(windows)]
    pub fn list_windows(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
    ) -> Result<Vec<CaptureTarget>, CoreError> {
        allowed(core, policy)?;
        let _gate = self.operation()?;
        let _dpi = native::DpiGuard::enter()?;
        let generation = self.generation();
        let mut candidates = Vec::new();
        let mut output = Vec::new();
        for mut t in SystemScreenCaptureProvider.list_targets()? {
            let Some(identity) = id_from_target(&t)
                .ok()
                .and_then(|id| native::identity(id).ok())
                .filter(|w| w.geometry == t.geometry)
            else {
                continue;
            };
            let ticket = token();
            candidates.push(Candidate {
                ticket: ticket.clone(),
                identity,
                name: t.name.clone(),
                expires: Instant::now() + Duration::from_secs(60),
            });
            t.id = ticket;
            output.push(t);
            if output.len() >= 100 {
                break;
            }
        }
        let mut s = self.lock();
        allowed(core, policy)?;
        if s.generation != generation {
            return Err(denied("Window selection cancelled"));
        }
        s.candidates = candidates;
        Ok(output)
    }
    #[cfg(windows)]
    pub fn start(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
        target_id: &str,
        generation: u64,
    ) -> Result<Status, CoreError> {
        allowed(core, policy)?;
        let _gate = self.operation()?;
        let _dpi = native::DpiGuard::enter()?;
        let (id, name) = {
            let s = self.lock();
            let candidate = s
                .candidates
                .iter()
                .find(|c| c.ticket == target_id && Instant::now() < c.expires)
                .ok_or_else(|| denied("Window selection expired; Find windows again"))?;
            (candidate.identity.clone(), candidate.name.clone())
        };
        let target = SystemScreenCaptureProvider
            .list_targets()?
            .into_iter()
            .find(|t| t.id == id.target_id() && t.name == name)
            .ok_or_else(|| denied("Window changed; refresh selection"))?;
        if native::identity(id.id)? != id || id.geometry != target.geometry {
            return Err(denied("Window identity or geometry changed"));
        }
        lc_core::audit::record_simple(
            &core.db,
            "ui",
            None,
            None,
            "computer_session_start",
            "allow",
            None,
            None,
            None,
        )?;
        {
            let mut s = self.lock();
            allowed(core, policy)?;
            if s.generation != generation || s.session.as_ref().is_some_and(active) {
                return Err(denied(
                    "Session start cancelled or another session is active",
                ));
            }
            s.session = Some(Session {
                id: token(),
                approved: id,
                name,
                expires: Instant::now() + SESSION_LIFETIME,
                actions: 0,
                frame: None,
            });
            s.history.clear();
            s.candidates.clear();
            Self::record(&mut s, "session", "started");
        }
        Ok(self.status())
    }
    #[cfg(windows)]
    pub fn observe(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
        provider: &dyn ScreenCaptureProvider,
        expected_session: Option<&str>,
    ) -> Result<(Observation, String), CoreError> {
        allowed(core, policy)?;
        let (full_enabled, target, generation) = {
            let inner = self.lock();
            (inner.full_enabled, observation_target(&inner), inner.generation)
        };
        let selected = if expected_session.is_none() && full_enabled {
            Some(self.select_full_target_checked(core, policy, target.as_deref(), Some((generation, target.as_deref())))?)
        } else { None };
        let expected_session = expected_session.or(selected.as_deref());
        let _gate = self.operation()?;
        let _dpi = native::DpiGuard::enter()?;
        let (id, approved) = {
            let mut s = self.lock();
            let a = s
                .session
                .as_mut()
                .filter(|s| active(s) && expected_session.is_none_or(|id| id == s.id))
                .ok_or_else(|| denied("No active locally approved session"))?;
            a.frame = None;
            (a.id.clone(), a.approved.clone())
        };
        let w = native::identity(approved.id)?;
        if !approved.same_window(&w) {
            self.stop();
            return Err(denied("Approved window identity changed"));
        }
        if !native::foreground(&w) {
            return Err(denied("Approved window must be foreground before observation; use computer_focus or activate manually"));
        }
        let scope = policy.snapshot().capture_scope;
        let layout = crate::screen_capture::display_layout()?;
        let image = provider.capture_control(&w.target_id(), &w.geometry, 1280, scope == crate::settings::CaptureScope::WindowsAndDisplays)?;
        if image.target.geometry != w.geometry
            || image.original_width != w.geometry.width
            || image.original_height != w.geometry.height
            || native::identity(w.id)? != w
            || !native::foreground(&w)
        {
            return Err(denied(
                "Screenshot geometry changed or cannot be mapped safely",
            ));
        }
        if image.png_bytes.len() > MAX_PNG {
            return Err(denied("Screenshot exceeds the bounded image budget"));
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(&image.png_bytes);
        let tree = native::tree(&w);
        let ui_tree_available = tree.is_ok();
        let elements = tree.unwrap_or_default();
        let focused = native::focused_signature(&w);
        let keyboard_block_reason = focused.as_ref().err().map(|e| e.message.clone());
        let focus = focused.ok();
        let meta=Observation{session_id:id.clone(),observation_id:token(),target_id:w.target_id(),width:image.returned_width,height:image.returned_height,geometry:w.geometry.clone(),foreground:native::foreground(&w),keyboard_ready:focus.is_some(),keyboard_block_reason,elements,ui_tree_available,ui_tree_note:"Bounded control-view snapshot; values omitted; password and unverified provider names suppressed. May be incomplete."};
        let mut s = self.lock();
        allowed(core, policy)?;
        let a = s
            .session
            .as_mut()
            .filter(|s| s.id == id && active(s))
            .ok_or_else(|| denied("Session stopped or expired"))?;
        if native::identity(w.id)? != w || !native::foreground(&w) || policy.snapshot().capture_scope != scope || crate::screen_capture::display_layout()? != layout {
            return Err(denied("Window, display layout or capture permission changed during observation"));
        }
        a.frame = Some(Frame {
            meta: meta.clone(),
            identity: w,
            created: Instant::now(),
            png: encoded.clone(),
            focus,
            scope,
            layout,
            consumed: false,
        });
        Self::record(&mut s, "observe", "captured");
        Ok((meta, encoded))
    }
    #[cfg(windows)]
    pub fn focus(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<ActionReceipt, CoreError> {
        allowed(core,policy)?;
        let (current,pinned) = {
            let inner=self.lock();
            let current=inner.session.as_ref().filter(|s|active(s)).map(|s|s.id.clone());
            let pinned=if inner.full_enabled && current.is_none() {
                observation_target(&inner).map(|id|(inner.generation,id))
            } else {None};
            (current,pinned)
        };
        let id = if let Some((generation,target))=pinned {
            self.select_full_target_checked(core,policy,Some(&target),Some((generation,Some(&target))))?
        } else {current.ok_or_else(||denied("No selected active window; select a target first"))?};
        self.focus_expected(core, policy, cancel, Some(&id))
    }
    #[cfg(windows)]
    pub fn focus_expected(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, cancel: &std::sync::atomic::AtomicBool, expected_session: Option<&str>) -> Result<ActionReceipt, CoreError> {
        self.focus_impl(core, policy, cancel, expected_session, "mcp")
    }
    #[cfg(windows)]
    pub fn activate_local(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, activation_id: &str) -> Result<Status, CoreError> {
        allowed(core,policy)?;
        let pinned = {
            let inner=self.lock();
            if inner.full_enabled {
                if inner.activation_id.as_deref()!=Some(activation_id) {return Err(denied("Selected target changed; refresh Settings"));}
                Some((inner.generation,observation_target(&inner).ok_or_else(||denied("No selected target"))?))
            } else {None}
        };
        let renewed = if let Some((generation,target))=pinned {
            Some(self.select_full_target_checked(core,policy,Some(&target),Some((generation,Some(&target))))?)
        } else {None};
        self.focus_impl(core, policy, &std::sync::atomic::AtomicBool::new(false), Some(renewed.as_deref().unwrap_or(activation_id)), "ui")?;
        Ok(self.status())
    }
    #[cfg(not(windows))]
    pub fn activate_local(&self, _: &CoreServices, _: &crate::settings::AgentPolicyState, _: &str) -> Result<Status, CoreError> {
        Err(denied("Windows only"))
    }
    #[cfg(windows)]
    fn focus_impl(&self, core: &CoreServices, policy: &crate::settings::AgentPolicyState, cancel: &std::sync::atomic::AtomicBool, expected_session: Option<&str>, source: &'static str) -> Result<ActionReceipt, CoreError> {
        allowed(core, policy)?;
        let _gate = self.operation()?;
        let _dpi = native::DpiGuard::enter()?;
        let (id, approved) = {
            let s = self.lock();
            let a = s
                .session
                .as_ref()
                .filter(|s| active(s) && expected_session.is_none_or(|id| id == s.id))
                .ok_or_else(|| denied("No active locally approved session"))?;
            (a.id.clone(), a.approved.clone())
        };
        let w = native::identity_for_focus(approved.id)?;
        if !approved.same_window(&w) {
            return Err(denied("Approved window identity changed"));
        }
        lc_core::audit::record_simple(
            &core.db,
            source,
            Some("computer_focus"),
            None,
            "computer_focus_intent",
            "allow",
            None,
            None,
            None,
        )?;
        let mut s = self.lock();
        allowed(core, policy)?;
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(denied("Request cancelled"));
        }
        let a = s
            .session
            .as_mut()
            .filter(|s| s.id == id && active(s))
            .ok_or_else(|| denied("Session stopped or expired"))?;
        a.frame = None;
        a.actions += 1;
        let result = native::focus(&w);
        Self::record(
            &mut s,
            "focus",
            if result.is_ok() {
                "activated"
            } else {
                "waiting for selected window or restore"
            },
        );
        result?;
        Ok(ActionReceipt {
            action: "focus",
            submitted: true,
            already_satisfied: false,
            next_step: "Call computer_observe before input.",
        })
    }
    #[cfg(windows)]
    pub fn action(
        &self,
        core: &CoreServices,
        policy: &crate::settings::AgentPolicyState,
        provider: &dyn ScreenCaptureProvider,
        args: ActionArgs,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<ActionReceipt, CoreError> {
        allowed(core, policy)?;
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(denied("Request cancelled"));
        }
        args.action.validate()?;
        let _gate = self.operation()?;
        let _dpi = native::DpiGuard::enter()?;
        let (meta, w, expected_focus, prior_png, scope, layout) = {
            let s = self.lock();
            let a = s
                .session
                .as_ref()
                .filter(|s| s.id == args.session_id && active(s))
                .ok_or_else(|| denied("No active locally approved session"))?;
            let f = a
                .frame
                .as_ref()
                .filter(|f| {
                    f.meta.observation_id == args.observation_id
                        && !f.consumed
                        && f.created.elapsed() < FRAME_LIFETIME
                })
                .ok_or_else(|| denied("Observation expired or used; observe again"))?;
            (
                f.meta.clone(),
                f.identity.clone(),
                f.focus.clone(),
                f.png.clone(),
                f.scope,
                f.layout.clone(),
            )
        };
        if native::identity(w.id)? != w {
            return Err(denied("Window geometry changed; observe again"));
        }
        if policy.snapshot().capture_scope != scope || crate::screen_capture::display_layout()? != layout {
            return Err(denied("Display layout or capture permission changed; observe again"));
        }
        let pts = points(&meta, &args.action)?;
        if pts.iter().any(|&(x,y)| !layout.iter().any(|d| { let g=&d.geometry; i64::from(x)>=i64::from(g.x) && i64::from(y)>=i64::from(g.y) && i64::from(x)<i64::from(g.x)+i64::from(g.width) && i64::from(y)<i64::from(g.y)+i64::from(g.height) })) {
            return Err(denied("Input point is outside connected displays"));
        }
        if matches!(
            args.action,
            Action::Click { .. }
                | Action::DoubleClick { .. }
                | Action::Drag { .. }
                | Action::Scroll { .. }
                | Action::ClickElement { .. }
        ) {
            if !native::foreground(&w) {
                return Err(denied("Approved window is not foreground"));
            }
            let fresh = provider.capture_control(&w.target_id(), &w.geometry, 1280, scope == crate::settings::CaptureScope::WindowsAndDisplays)?;
            if fresh.target.geometry != w.geometry
                || fresh.original_width != w.geometry.width
                || fresh.original_height != w.geometry.height
                || fresh.returned_width != meta.width
                || fresh.returned_height != meta.height
                || fresh.png_bytes.len() > MAX_PNG
                || native::identity(w.id)? != w
                || !native::foreground(&w)
            {
                return Err(denied("Window changed before input; observe again"));
            }
            let old_bytes = base64::engine::general_purpose::STANDARD
                .decode(prior_png)
                .map_err(|_| fail("Stored frame decode failed"))?;
            let old = image::load_from_memory_with_format(&old_bytes, image::ImageFormat::Png)
                .map_err(|_| fail("Stored frame decode failed"))?
                .to_rgb8();
            let new =
                image::load_from_memory_with_format(&fresh.png_bytes, image::ImageFormat::Png)
                    .map_err(|_| fail("Fresh frame decode failed"))?
                    .to_rgb8();
            for &(x, y) in &pts {
                let sx = ((i64::from(x) - i64::from(w.geometry.x)) * i64::from(meta.width)
                    / i64::from(w.geometry.width)) as u32;
                let sy = ((i64::from(y) - i64::from(w.geometry.y)) * i64::from(meta.height)
                    / i64::from(w.geometry.height)) as u32;
                if !region_stable(&old, &new, sx, sy) {
                    return Err(denied("Target image region changed; observe again"));
                }
            }
        }
        // Semantic actions must resolve to the same element on a fresh tree.
        if let Action::ClickElement { element_id } = args.action {
            let old = meta
                .elements
                .iter()
                .find(|e| e.id == element_id)
                .ok_or_else(|| denied("Unknown element"))?;
            let current = native::tree(&w)?;
            if current
                .iter()
                .filter(|e| {
                    e.enabled
                        && e.visible
                        && e.name == old.name
                        && e.control_type == old.control_type
                        && e.bounds == old.bounds
                        && e.automation_id == old.automation_id
                        && e.class_name == old.class_name
                        && !old.runtime_id.is_empty()
                        && e.runtime_id == old.runtime_id
                        && e.provider == old.provider
                })
                .count()
                != 1
            {
                return Err(denied("Element changed; observe again"));
            }
        }
        let semantic = if let Some(id) = args.action.semantic_id() {
            let element = meta
                .elements
                .iter()
                .find(|e| e.id == id)
                .ok_or_else(|| denied("Unknown element"))?;
            Some(native::prepare_semantic(&w, element, &args.action, &pts)?)
        } else {
            None
        };
        let inputs = if matches!(args.action, Action::Focus { .. }) || semantic.is_some() {
            None
        } else {
            Some(native::prepare(
                &w,
                &args.action,
                &pts,
                expected_focus.as_ref(),
            )?)
        };
        // Write a durable intent record before submitting any input. It never contains text,
        // keystrokes, titles, coordinates or image bytes.
        lc_core::audit::record_simple(
            &core.db,
            "mcp",
            Some("computer_action"),
            None,
            "computer_action_intent",
            "allow",
            None,
            None,
            Some(serde_json::json!({"action":args.action.label()})),
        )?;
        if policy.snapshot().capture_scope != scope || crate::screen_capture::display_layout()? != layout {
            return Err(denied("Display layout or capture permission changed before input"));
        }
        // Audit I/O may have delayed the action. Recheck the exact focused UIA
        // element before admission, without holding the revocation mutex.
        if matches!(args.action, Action::Type { .. } | Action::Keypress { .. }) {
            native::check_keyboard(&w, expected_focus.as_ref())?;
        }
        let mut s = self.lock();
        allowed(core, policy)?;
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(denied("Request cancelled"));
        }
        let a = s
            .session
            .as_mut()
            .filter(|s| s.id == args.session_id && active(s))
            .ok_or_else(|| denied("Session stopped or expired"))?;
        let f = a
            .frame
            .as_mut()
            .filter(|f| {
                f.meta.observation_id == args.observation_id
                    && !f.consumed
                    && f.created.elapsed() < FRAME_LIFETIME
            })
            .ok_or_else(|| denied("Observation expired or used"))?;
        f.consumed = true;
        a.actions += 1;
        let result = if let Some(prepared) = semantic {
            // A provider may block. Do not hold the session mutex across COM.
            // Admission is consumed before releasing it; Stop revokes future work,
            // not an already admitted provider call.
            drop(s);
            let result = prepared.execute(&w, &pts, || {
                allowed(core, policy)?;
                if policy.snapshot().capture_scope != scope || crate::screen_capture::display_layout()? != layout { return Err(denied("Display layout or capture permission changed before semantic action")); }
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(denied("Request cancelled"));
                }
                let inner = self.lock();
                if !inner
                    .session
                    .as_ref()
                    .is_some_and(|a| a.id == args.session_id && Instant::now() < a.expires)
                {
                    return Err(denied("Session revoked"));
                }
                Ok(())
            });
            s = self.lock();
            result
        } else {
            match inputs {
                Some(inputs) => native::submit(&w, &inputs, &pts).map(|()| true),
                None => native::focus(&w).map(|()| true),
            }
        };
        if s.session.as_ref().is_some_and(|a| a.id == args.session_id) {
            Self::record(
                &mut s,
                args.action.label(),
                match &result {
                    Ok(true) => "submitted",
                    Ok(false) => "already satisfied",
                    Err(_) => "failed; inspect before retry",
                },
            );
        }
        let submitted = result?;
        Ok(ActionReceipt{action:args.action.label(),submitted,already_satisfied:!submitted,next_step:"Check the next observation. Input submission is not proof that the intended UI outcome occurred."})
    }
}
#[cfg(not(windows))]
impl ComputerUse {
    pub fn list_windows(
        &self,
        _: &CoreServices,
        _: &crate::settings::AgentPolicyState,
    ) -> Result<Vec<CaptureTarget>, CoreError> {
        Err(denied("Windows only"))
    }
    pub fn start(
        &self,
        _: &CoreServices,
        _: &crate::settings::AgentPolicyState,
        _: &str,
        _: u64,
    ) -> Result<Status, CoreError> {
        Err(denied("Windows only"))
    }
    pub fn observe(
        &self,
        _: &CoreServices,
        _: &crate::settings::AgentPolicyState,
        _: &dyn ScreenCaptureProvider,
        _: Option<&str>,
    ) -> Result<(Observation, String), CoreError> {
        Err(denied("Windows only"))
    }
    pub fn focus(
        &self,
        _: &CoreServices,
        _: &crate::settings::AgentPolicyState,
        _: &std::sync::atomic::AtomicBool,
    ) -> Result<ActionReceipt, CoreError> {
        Err(denied("Windows only"))
    }
    pub fn action(
        &self,
        _: &CoreServices,
        _: &crate::settings::AgentPolicyState,
        _: &dyn ScreenCaptureProvider,
        _: ActionArgs,
        _: &std::sync::atomic::AtomicBool,
    ) -> Result<ActionReceipt, CoreError> {
        Err(denied("Windows only"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_action_variants_decode_and_validate() {
        let cases = [
            serde_json::json!({"kind":"focus"}),
            serde_json::json!({"kind":"move","x":10,"y":20}),
            serde_json::json!({"kind":"click","x":10,"y":20}),
            serde_json::json!({"kind":"double_click","x":10,"y":20}),
            serde_json::json!({"kind":"drag","x":10,"y":20,"to_x":30,"to_y":40}),
            serde_json::json!({"kind":"scroll","x":10,"y":20,"vertical":-2,"horizontal":1}),
            serde_json::json!({"kind":"type","text":"Kiểm thử 😀"}),
            serde_json::json!({"kind":"keypress","key":"ctrl+a"}),
            serde_json::json!({"kind":"click_element","element_id":1}),
            serde_json::json!({"kind":"invoke_element","element_id":1}),
            serde_json::json!({"kind":"set_value","element_id":1,"value":""}),
            serde_json::json!({"kind":"set_checked","element_id":1,"checked":true}),
            serde_json::json!({"kind":"select_element","element_id":1}),
            serde_json::json!({"kind":"set_expanded","element_id":1,"expanded":false}),
        ];
        for payload in cases {
            let expected = payload["kind"].as_str().unwrap().to_owned();
            let action: Action = serde_json::from_value(payload).unwrap();
            assert_eq!(action.label(), expected);
            assert!(action.validate().is_ok(), "{expected}");
        }
        for invalid in [
            serde_json::json!({"kind":"move","x":-1,"y":0}),
            serde_json::json!({"kind":"click","x":0,"y":0,"button":"unknown"}),
            serde_json::json!({"kind":"focus","window_id":42}),
            serde_json::json!({"kind":"invoke_element"}),
            serde_json::json!({"kind":"keypress","key":"alt+f4"}),
            serde_json::json!({"kind":"scroll","x":0,"y":0}),
            serde_json::json!({"kind":"type","text":"line\n"}),
        ] {
            let rejected = serde_json::from_value::<Action>(invalid.clone())
                .map(|a| a.validate().is_err())
                .unwrap_or(true);
            assert!(rejected, "Unexpected accepted action: {invalid}");
        }
    }

    #[test]
    fn launch_requires_exact_app_name_not_path_or_extra_args() {
        for name in ["Best Notepad", "Visual Studio Code"] {
            assert!(LaunchAppArgs { app_name: name.into() }.validate().is_ok());
        }
        for name in ["", " C", "C:\\Windows\\notepad.exe", "../app", "https://example.com", "a\n"] {
            assert!(LaunchAppArgs { app_name: name.into() }.validate().is_err());
        }
        assert!(serde_json::from_value::<LaunchAppArgs>(serde_json::json!({"app_name":"Best Notepad","args":["test"]})).is_err());
    }
    #[test]
    fn window_target_identity_survives_move_but_rejects_reused_handle() {
        let original = WindowIdentity {
            id: 42, pid: 5, thread: 9, created: 123,
            geometry: CaptureGeometry { x: -2560, y: -180, width: 800, height: 600 },
        };
        let mut changed = original.clone();
        changed.geometry.x = 2560;
        changed.geometry.width = 1200;
        assert_eq!(original.target_id(), changed.target_id());
        assert!(original.same_window(&changed));
        assert_ne!(original, changed);
        changed.created += 1;
        assert_ne!(original.target_id(), changed.target_id());
        assert!(!original.same_window(&changed));
    }

    #[test]
    fn keyboard_focus_identity_distinguishes_identical_controls() {
        let original = FocusIdentity {
            kind: 50004,
            id: String::new(),
            class: "Edit".into(),
            bounds: [10, 20, 100, 40],
            runtime_id: vec![42, 1],
            provider: (100, 1234),
        };
        let mut replacement = original.clone();
        replacement.runtime_id = vec![42, 2];
        assert_ne!(original, replacement);
        assert_eq!(original, original.clone());
    }

    #[test]
    fn negative_monitor_and_scaled_capture() {
        let g = CaptureGeometry {
            x: -278,
            y: -1440,
            width: 2560,
            height: 1440,
        };
        assert_eq!(pixel(&g, 1280, 720, 0, 0).unwrap(), (-277, -1439));
        assert_eq!(pixel(&g, 1280, 720, 1279, 719).unwrap(), (2281, -1));
        assert!(pixel(&g, 1280, 720, 1280, 0).is_err());
        assert!(normalize_point(-278, -1440, -278, -1440, 2560, 2520).is_ok());
        assert!(normalize_point(-279, -1440, -278, -1440, 2560, 2520).is_err());
    }
    #[test]
    fn validation_limits() {
        assert!(Action::Type {
            text: "a".repeat(129)
        }
        .validate()
        .is_err());
        assert!(Action::Type {
            text: "abc\n".into()
        }
        .validate()
        .is_err());
        assert!(Action::Type {
            text: "Tiếng Việt".into()
        }
        .validate()
        .is_ok());
        assert!(Action::Keypress {
            key: "win+r".into()
        }
        .validate()
        .is_err());
        assert!(Action::Scroll {
            x: 0,
            y: 0,
            vertical: i32::MIN,
            horizontal: 0
        }
        .validate()
        .is_err());
    }
    #[test]
    fn no_session_and_stop_are_safe() {
        let c = ComputerUse::default();
        assert!(!c.status().active);
        assert!(c.preview("missing").is_none());
        c.stop();
        assert!(!c.status().active);
    }
    #[test]
    fn localized_guard_accepts_unrelated_changes_and_rejects_target_changes() {
        let old = image::RgbImage::from_pixel(50, 50, image::Rgb([0, 0, 0]));
        let mut new = old.clone();
        new.put_pixel(0, 0, image::Rgb([255, 255, 255]));
        assert!(region_stable(&old, &new, 25, 25));
        for y in 17..34 {
            for x in 17..34 {
                new.put_pixel(x, y, image::Rgb([255, 255, 255]));
            }
        }
        assert!(!region_stable(&old, &new, 25, 25));
        assert!(!region_stable(&old, &new, 50, 25));
    }
    #[test]
    fn stop_revokes_candidates_and_frame_even_with_full_access_elsewhere() {
        let c = ComputerUse::default();
        let generation = c.generation();
        let identity = WindowIdentity {
            id: 1,
            pid: 2,
            thread: 3,
            created: 4,
            geometry: CaptureGeometry {
                x: -50,
                y: 20,
                width: 100,
                height: 100,
            },
        };
        c.lock().candidates.push(Candidate {
            ticket: "ticket".into(),
            identity: identity.clone(),
            name: "Test".into(),
            expires: Instant::now() + Duration::from_secs(60),
        });
        c.lock().session = Some(Session {
            id: "session".into(),
            approved: identity,
            name: "Test".into(),
            expires: Instant::now() + Duration::from_secs(60),
            actions: 0,
            frame: None,
        });
        assert!(c.status().active);
        c.stop();
        assert!(!c.status().active);
        assert_ne!(c.generation(), generation);
        assert!(c.lock().candidates.is_empty());
    }
    #[test]
    fn standing_permission_is_local_and_revocable() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreServices::open(&dir.path().join("test.db")).unwrap();
        let disabled = crate::settings::AgentPolicyState::default();
        let policy = crate::settings::AgentPolicyState::from_settings(&crate::settings::AppSettings {
            screen_capture_enabled: true, ..Default::default()
        });
        let c = ComputerUse::default();
        assert!(!c.status().full_enabled);
        let generation = c.generation();
        assert!(c.enable_full(&core, &disabled, generation).is_err());
        core.pause.set(true);
        assert!(c.enable_full(&core, &policy, generation).is_err());
        core.pause.set(false);
        assert!(c.enable_full(&core, &policy, generation).unwrap().full_enabled);
        assert!(c.remote_status(&core, &policy).unwrap().full_enabled);
        c.stop();
        assert!(!c.status().full_enabled);
        assert!(c.enable_full(&core, &policy, generation).is_err());
        assert!(c.select_full_target(&core, &policy, None).is_err());
    }
    #[test]
    fn selected_target_survives_expiry_and_cannot_follow_foreground() {
        let c = ComputerUse::default();
        let w = WindowIdentity { id: 10, pid: 20, thread: 30, created: 40,
            geometry: CaptureGeometry { x: 0, y: 0, width: 100, height: 100 } };
        let target = w.target_id();
        {
            let mut inner = c.lock();
            inner.full_enabled = true;
            inner.selected = Some((w.clone(), "Pinned".into()));
            inner.activation_id = Some("pinned-activation".into());
            inner.session = Some(Session { id: "expired".into(), approved: w, name: "Pinned".into(),
                expires: Instant::now()-Duration::from_secs(1), actions: 0, frame: None });
        }
        c.expire();
        assert_eq!(observation_target(&c.lock()).as_deref(),Some(target.as_str()));
        assert_eq!(c.status().window_name.as_deref(),Some("Pinned"));
        assert_eq!(c.status().activation_id.as_deref(),Some("pinned-activation"));
        assert!(!c.status().active);
        c.stop();
        assert!(observation_target(&c.lock()).is_none());
        assert!(c.status().activation_id.is_none());
    }
    #[test]
    fn wait_and_local_activation_reject_stale_or_revoked_session() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreServices::open(&dir.path().join("test.db")).unwrap();
        let policy = crate::settings::AgentPolicyState::from_settings(&crate::settings::AppSettings {
            screen_capture_enabled: true, ..Default::default()
        });
        let c = ComputerUse::default();
        assert!(c.window_wait_status(&core,&policy,"old").is_err());
        assert!(c.activate_local(&core,&policy,"old").is_err());
        assert!(WaitWindowArgs { session_id: "id".into(), timeout_ms: 8001 }.validate().is_err());
        assert!(WaitWindowArgs { session_id: "".into(), timeout_ms: 500 }.validate().is_err());
        assert!(WaitWindowArgs { session_id: "id".into(), timeout_ms: 500 }.validate().is_ok());
        c.enable_full(&core,&policy,c.generation()).unwrap();
        let w = WindowIdentity { id: 0, pid: 0, thread: 0, created: 0,
            geometry: CaptureGeometry { x: 0, y: 0, width: 100, height: 100 } };
        {
            let mut inner=c.lock();
            inner.selected=Some((w.clone(),"Fixture".into()));
            inner.activation_id=Some("current-activation".into());
            inner.session=Some(Session { id:"current".into(), approved:w, name:"Fixture".into(),
                expires:Instant::now()+Duration::from_secs(10), actions:0, frame:None });
        }
        assert_eq!(c.window_wait_status(&core,&policy,"current").unwrap().session_id.as_deref(),Some("current"));
        assert!(c.window_wait_status(&core,&policy,"old").is_err());
        assert!(c.activate_local(&core,&policy,"old").is_err());
        assert!(c.activate_local(&core,&policy,"current").is_err());
        assert_eq!(c.status().activation_id.as_deref(),Some("current-activation"));
        assert_eq!(c.status().actions,0);
        core.pause.set(true);
        assert!(c.window_wait_status(&core,&policy,"current").is_err());
        assert!(c.activate_local(&core,&policy,"current").is_err());
        core.pause.set(false);
        c.stop();
        assert!(c.window_wait_status(&core,&policy,"current").is_err());
        assert!(c.activate_local(&core,&policy,"current").is_err());
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "Creates a disposable WinForms window; verifies pinned session renewal without input"]
    fn real_pinned_target_renews_after_expiry() {
        use std::process::{Child,Command};
        struct Fixture(Child);
        impl Drop for Fixture {
            fn drop(&mut self) { let _=self.0.kill(); let _=self.0.wait(); }
        }
        let _dpi=native::DpiGuard::enter().unwrap();
        let title=format!("MCP pinned renewal {:x}",rand::random::<u64>());
        let script=r#"
Add-Type -AssemblyName System.Windows.Forms
$form=New-Object System.Windows.Forms.Form
$form.Text=$env:MCP_TEST_TITLE
$form.Width=360
$form.Height=180
[void]$form.ShowDialog()
"#;
        let mut fixture=Fixture(Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-STA","-WindowStyle","Hidden","-Command",script])
            .env("MCP_TEST_TITLE",&title).spawn().unwrap());
        let deadline=Instant::now()+Duration::from_secs(15);
        let target=loop {
            if let Some(t)=SystemScreenCaptureProvider.list_targets().unwrap_or_default().into_iter()
                .find(|t|t.kind==CaptureTargetKind::Window&&t.name==title) {break t.id;}
            assert!(Instant::now()<deadline,"Fixture window was not discovered");
            std::thread::sleep(Duration::from_millis(100));
        };
        let dir=tempfile::tempdir().unwrap();
        let core=CoreServices::open(&dir.path().join("test.db")).unwrap();
        let policy=crate::settings::AgentPolicyState::from_settings(&crate::settings::AppSettings{screen_capture_enabled:true,..Default::default()});
        let c=ComputerUse::default();
        c.enable_full(&core,&policy,c.generation()).unwrap();
        let old=c.select_full_target(&core,&policy,Some(&target)).unwrap();
        let ticket=c.status().activation_id.unwrap();
        assert_eq!(c.status().target_available,Some(true));
        c.lock().session.as_mut().unwrap().expires=Instant::now()-Duration::from_secs(1);
        c.expire();
        assert!(c.status().session_id.is_none());
        let renewed=c.select_full_target_checked(&core,&policy,Some(&target),Some((c.generation(),Some(&target)))).unwrap();
        assert_ne!(old,renewed);
        assert_eq!(c.status().activation_id.as_deref(),Some(ticket.as_str()));
        assert_eq!(c.status().target_id.as_deref(),Some(target.as_str()));
        assert!(c.window_wait_status(&core,&policy,&old).is_err());
        assert!(c.activate_local(&core,&policy,&old).is_err());
        fixture.0.kill().unwrap();
        let _=fixture.0.wait();
        assert_eq!(c.status().target_available,Some(false));
        assert!(c.activate_local(&core,&policy,&ticket).is_err());
        c.stop();
        assert!(c.status().activation_id.is_none());
        assert!(c.activate_local(&core,&policy,&ticket).is_err());
        println!("PASS real window pin survives expiry; old session, closed target and revoked activation rejected");
    }
    #[test]
    fn expired_session_is_discarded() {
        let c = ComputerUse::default();
        c.lock().session = Some(Session {
            id: "session".into(),
            approved: WindowIdentity {
                id: 1,
                pid: 2,
                thread: 3,
                created: 4,
                geometry: CaptureGeometry {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 100,
                },
            },
            name: "Test".into(),
            expires: Instant::now() - Duration::from_secs(1),
            actions: 0,
            frame: None,
        });
        c.expire();
        assert!(!c.status().active);
        assert!(c.lock().session.is_none());
    }
    #[test]
    fn semantic_validation_and_bounded_wait() {
        assert!(Action::SetValue {
            element_id: 1,
            value: "".into()
        }
        .validate()
        .is_ok());
        assert!(Action::SetValue {
            element_id: 1,
            value: "x".repeat(1025)
        }
        .validate()
        .is_err());
        assert!(Action::SetValue {
            element_id: 1,
            value: "a\n".into()
        }
        .validate()
        .is_err());
        let mut wait = WaitElementArgs {
            session_id: "session".into(),
            name: None,
            role: None,
            pattern: None,
            timeout_ms: 4000,
        };
        assert!(wait.validate().is_err());
        wait.role = Some("button".into());
        assert!(wait.validate().is_ok());
        wait.timeout_ms = 8001;
        assert!(wait.validate().is_err());
    }
    #[test]
    fn end_session_cannot_revoke_a_different_session() {
        let c = ComputerUse::default();
        c.lock().session = Some(Session {
            id: "current".into(),
            approved: WindowIdentity {
                id: 1,
                pid: 2,
                thread: 3,
                created: 4,
                geometry: CaptureGeometry {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 100,
                },
            },
            name: "Test".into(),
            expires: Instant::now() + Duration::from_secs(60),
            actions: 0,
            frame: None,
        });
        assert!(c
            .end_session(EndSessionArgs {
                session_id: "stale".into()
            })
            .is_err());
        assert!(c.status().active);
        assert!(c
            .end_session(EndSessionArgs {
                session_id: "current".into()
            })
            .is_ok());
        assert!(!c.status().active);
    }
}
