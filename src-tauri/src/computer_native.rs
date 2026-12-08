//! Windows input and UI Automation. Never bypass Windows foreground or UIPI rules.
use crate::computer_use::{fail, Action, Element, MouseButton, WindowIdentity};
use crate::screen_capture::CaptureGeometry;
use lc_core::error::CoreError;
use windows::{
    core::Interface,
    Win32::{
        Foundation::{CloseHandle, FILETIME, HWND, POINT, RECT},
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
        },
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::{
            Accessibility::*,
            HiDpi::{
                SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            },
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

pub struct DpiGuard(DPI_AWARENESS_CONTEXT);
impl DpiGuard {
    pub fn enter() -> Result<Self, CoreError> {
        let old =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.0.is_null() {
            return Err(fail("Cannot establish physical-pixel DPI context"));
        }
        Ok(Self(old))
    }
}
impl Drop for DpiGuard {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn hwnd(id: u32) -> HWND {
    HWND(id as usize as *mut _)
}
pub fn identity(id: u32) -> Result<WindowIdentity, CoreError> {
    identity_impl(id, false)
}
pub fn identity_for_focus(id: u32) -> Result<WindowIdentity, CoreError> {
    identity_impl(id, true)
}
fn identity_impl(id: u32, allow_minimized: bool) -> Result<WindowIdentity, CoreError> {
    let h = hwnd(id);
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if thread == 0
        || pid == 0
        || pid == std::process::id()
        || !unsafe { IsWindowVisible(h) }.as_bool()
        || (!allow_minimized && unsafe { IsIconic(h) }.as_bool())
        || unsafe { GetAncestor(h, GA_ROOT) } != h
    {
        return Err(fail(
            "Select a visible, non-minimized top-level application window (not MCP Manager)",
        ));
    }
    // DWM bounds match xcap window geometry in physical screen coordinates.
    let mut rect = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .map_err(|_| fail("Cannot establish window frame bounds"))?;
    let width = rect
        .right
        .checked_sub(rect.left)
        .filter(|v| *v > 0)
        .ok_or_else(|| fail("Invalid window width"))? as u32;
    let height = rect
        .bottom
        .checked_sub(rect.top)
        .filter(|v| *v > 0)
        .ok_or_else(|| fail("Invalid window height"))? as u32;
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|_| fail("Cannot verify approved process identity"))?;
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let times =
        unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) };
    let _ = unsafe { CloseHandle(process) };
    times.map_err(|_| fail("Cannot verify process creation time"))?;
    let created = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    Ok(WindowIdentity {
        id,
        pid,
        thread,
        created,
        geometry: CaptureGeometry {
            x: rect.left,
            y: rect.top,
            width,
            height,
        },
    })
}
pub fn foreground_identity() -> Result<WindowIdentity, CoreError> {
    let h = unsafe { GetForegroundWindow() };
    if h.0.is_null() { return Err(fail("No foreground window")); }
    identity(h.0 as usize as u32)
}
pub fn foreground(w: &WindowIdentity) -> bool {
    unsafe { GetForegroundWindow() == hwnd(w.id) }
}
pub fn focus(w: &WindowIdentity) -> Result<(), CoreError> {
    if !w.same_window(&identity_for_focus(w.id)?) {
        return Err(fail("Window changed; observe again"));
    }
    if foreground(w) && !unsafe { IsIconic(hwnd(w.id)) }.as_bool() {
        return Ok(());
    }
    // Restore via the documented Windows API. Do not attach input threads,
    // simulate Alt, alter system focus policy, or force a foreground grant.
    if unsafe { IsIconic(hwnd(w.id)) }.as_bool() {
        let _ = unsafe { ShowWindowAsync(hwnd(w.id), SW_RESTORE) };
        // Restore is asynchronous; do not request focus against a minimized
        // window before its normal geometry/identity has become available.
        for _ in 0..8 {
            if identity(w.id).is_ok_and(|current| w.same_window(&current)) { break; }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
    if !identity(w.id).is_ok_and(|current| w.same_window(&current)) {
        return Err(fail("Selected window did not finish restoring; inspect its state"));
    }
    if foreground(w) { return Ok(()); }
    let _ = unsafe { SetForegroundWindow(hwnd(w.id)) };
    for _ in 0..8 {
        if foreground(w) && identity(w.id).is_ok_and(|current| w.same_window(&current)) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    // Request attention on the intended taskbar button without stealing focus.
    if identity_for_focus(w.id).is_ok_and(|current| w.same_window(&current)) {
        let request = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: hwnd(w.id), dwFlags: FLASHW_TRAY, uCount: 3, dwTimeout: 0,
        };
        let _ = unsafe { FlashWindowEx(&request) };
    }
    Err(fail("Windows denied foreground activation; click the selected window or its flashing taskbar button, then observe the same target"))
}
// Only launch locally registered Start-menu shortcuts. No remote path,
// command line, shell string, URI or elevation verb is accepted.
pub(crate) fn installed_apps() -> Vec<(String, std::path::PathBuf)> {
    let mut todo = Vec::new();
    for var in ["APPDATA", "ProgramData"] {
        if let Some(root) = std::env::var_os(var) {
            todo.push((std::path::PathBuf::from(root).join("Microsoft/Windows/Start Menu/Programs"), 0));
        }
    }
    scan_app_shortcuts(todo)
}
fn scan_app_shortcuts(mut todo: Vec<(std::path::PathBuf, usize)>) -> Vec<(String, std::path::PathBuf)> {
    use std::os::windows::fs::MetadataExt;
    let mut result = Vec::new();
    let mut visited = 0usize;
    while let Some((dir, depth)) = todo.pop() {
        if visited >= 4096 { break; }
        if depth > 8 { continue; }
        let Ok(meta) = std::fs::symlink_metadata(&dir) else { continue };
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 { continue; }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 4096 { break; }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            // Do not follow reparse points out of the registered menu roots.
            if meta.file_attributes() & 0x400 != 0 { continue; }
            if meta.is_dir() {
                todo.push((path, depth + 1));
            } else if meta.is_file() && path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("lnk")) {
                if let Some(name) = path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty() && s.chars().count() <= 160) {
                    result.push((name.to_string(), path.clone()));
                }
            }
        }
    }
    result.sort_by(|a,b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then(a.1.cmp(&b.1)));
    result
}
pub(crate) fn resolve_app(name: &str) -> Result<std::path::PathBuf, CoreError> {
    let mut matches = installed_apps().into_iter().filter(|(n,_)| n.eq_ignore_ascii_case(name));
    let (_, path) = matches.next().ok_or_else(|| fail("Application not found in Start menu; call computer_list_apps"))?;
    if matches.next().is_some() { return Err(fail("Application name is ambiguous; use the desktop Start menu")); }
    Ok(path)
}
pub(crate) fn launch_app(path: &std::path::Path) -> Result<(), CoreError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok().map_err(|_| fail("Windows Shell COM initialization failed"))?;
    let _com = ComGuard;
    let file: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // Shell launch is performed by the desktop manager, not a managed developer
    // command process tree that gets killed when the request completes.
    let result = unsafe { windows::Win32::UI::Shell::ShellExecuteW(
        None, w!("open"), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL,
    ) };
    if result.0 as isize <= 32 { return Err(fail("Windows Shell rejected application launch")); }
    Ok(())
}
#[cfg(test)]
#[test]
fn app_discovery_only_lists_shortcut_names() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("Apps");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("Best Notepad.lnk"), b"fixture").unwrap();
    std::fs::write(dir.path().join("program.exe"), b"fixture").unwrap();
    std::fs::write(dir.path().join("website.url"), b"fixture").unwrap();
    let apps = scan_app_shortcuts(vec![(dir.path().to_owned(), 0)]);
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].0, "Best Notepad");
    assert_eq!(apps[0].1, sub.join("Best Notepad.lnk"));
}

fn checked_point(w: &WindowIdentity, x: i32, y: i32) -> Result<(i32, i32), CoreError> {
    let g = &w.geometry;
    if i64::from(x) < i64::from(g.x)
        || i64::from(y) < i64::from(g.y)
        || i64::from(x) >= i64::from(g.x) + i64::from(g.width)
        || i64::from(y) >= i64::from(g.y) + i64::from(g.height)
    {
        return Err(fail("Point outside approved window"));
    }
    let p = POINT { x, y };
    let hit = unsafe { WindowFromPoint(p) };
    if hit.0.is_null() || unsafe { GetAncestor(hit, GA_ROOT) } != hwnd(w.id) {
        return Err(fail("Point is occluded or outside the approved window"));
    }
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    crate::computer_use::normalize_point(x, y, vx, vy, vw, vh)
}
fn mouse(dx: i32, dy: i32, flags: MOUSE_EVENT_FLAGS, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn movement(x: i32, y: i32) -> INPUT {
    mouse(
        x,
        y,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        0,
    )
}
fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn button_flags(button: MouseButton) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) {
    match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    }
}
fn no_held_input() -> bool {
    [
        VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
    ]
    .iter()
    .all(|k| unsafe { GetAsyncKeyState(k.0 as i32) } >= 0)
}
struct ComGuard;
impl ComGuard {
    fn enter() -> Result<Self, CoreError> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|_| fail("UI Automation COM initialization failed"))?;
        Ok(Self)
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
fn automation() -> Result<IUIAutomation, CoreError> {
    let a: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
        .map_err(|_| fail("Windows UI Automation unavailable"))?;
    if let Ok(v) = a.cast::<IUIAutomation2>() {
        unsafe { v.SetConnectionTimeout(500) }
            .map_err(|_| fail("Cannot bound UI Automation connection"))?;
        unsafe { v.SetTransactionTimeout(500) }
            .map_err(|_| fail("Cannot bound UI Automation transaction"))?;
    } else {
        return Err(fail("Bounded UI Automation unavailable"));
    }
    Ok(a)
}
pub fn tree(w: &WindowIdentity) -> Result<Vec<Element>, CoreError> {
    let _com = ComGuard::enter()?;
    let a = automation()?;
    Ok(tree_nodes(w, &a)?.into_iter().map(|(e, _)| e).collect())
}
fn runtime_id(node: &IUIAutomationElement) -> Vec<i32> {
    use windows::Win32::System::Ole::{
        SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize,
        SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype,
    };
    let Ok(ptr) = (unsafe { node.GetRuntimeId() }) else {
        return vec![];
    };
    if ptr.is_null() {
        return vec![];
    }
    let read = || -> windows::core::Result<Vec<i32>> {
        unsafe {
            if SafeArrayGetDim(ptr) != 1
                || SafeArrayGetElemsize(ptr) != 4
                || SafeArrayGetVartype(ptr)? != windows::Win32::System::Variant::VT_I4
            {
                return Ok(vec![]);
            }
            let l = SafeArrayGetLBound(ptr, 1)?;
            let r = SafeArrayGetUBound(ptr, 1)?;
            if i64::from(r) - i64::from(l) + 1 > 64 || r < l {
                return Ok(vec![]);
            }
            let mut out = Vec::new();
            for i in l..=r {
                let mut v = 0i32;
                SafeArrayGetElement(ptr, &i, (&mut v as *mut i32).cast())?;
                out.push(v);
            }
            Ok(out)
        }
    };
    let result = read().unwrap_or_default();
    let _ = unsafe { SafeArrayDestroy(ptr) };
    result
}
// A renderer PID is not an authorization boundary by itself. Prove both
// UIA ancestry to the exact target and a live process/embedded HWND relation.
#[derive(Default)]
struct ProcessLineage(std::collections::HashMap<u32, u32>);
impl ProcessLineage {
    fn snapshot() -> Self {
        use windows::Win32::System::Diagnostics::ToolHelp::*;
        let Ok(handle) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return Self::default() };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut parents = std::collections::HashMap::new();
        if unsafe { Process32FirstW(handle, &mut entry) }.is_ok() {
            loop {
                parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                if unsafe { Process32NextW(handle, &mut entry) }.is_err() { break; }
            }
        }
        let _ = unsafe { CloseHandle(handle) };
        Self(parents)
    }
    fn linked(&self, child: u32, ancestor: u32) -> bool {
        lineage_matches(child, ancestor, &self.0, process_birth)
    }
}
fn process_birth(pid: u32) -> Option<u64> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let result = unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) };
    let _ = unsafe { CloseHandle(h) };
    result.ok()?;
    Some((u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
}
fn lineage_matches(mut child: u32, ancestor: u32, parents: &std::collections::HashMap<u32,u32>, birth: impl Fn(u32)->Option<u64>) -> bool {
    if child == 0 || ancestor == 0 { return false; }
    let Some(mut age) = birth(child) else { return false };
    for _ in 0..24 {
        if child == ancestor { return true; }
        let Some(&parent) = parents.get(&child) else { return false };
        if parent == 0 || parent == child { return false; }
        let Some(parent_age) = birth(parent) else { return false };
        // Reject a recycled PID masquerading as the original parent.
        if parent_age >= age { return false; }
        child = parent;
        age = parent_age;
    }
    false
}
fn non_password(node: &IUIAutomationElement) -> bool {
    if !matches!(unsafe { node.CurrentIsPassword() }, Ok(v) if !v.as_bool()) { return false; }
    // Some Chromium and custom providers surface accessibility through MSAA.
    // Treat its protected-state bit as an additional veto; never read values.
    if let Ok(legacy) = unsafe { node.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId) } {
        const STATE_SYSTEM_PROTECTED: u32 = 0x2000_0000;
        if !matches!(unsafe { legacy.CurrentState() }, Ok(state) if state & STATE_SYSTEM_PROTECTED == 0) { return false; }
    }
    true
}
fn verified_element(
    a: &IUIAutomation, root: &IUIAutomationElement, node: &IUIAutomationElement,
    w: &WindowIdentity, lineage: &ProcessLineage,
) -> bool {
    let Ok(pid) = (unsafe { node.CurrentProcessId() }) else { return false };
    if pid <= 0 || pid as u32 == std::process::id() { return false; }
    let pid = pid as u32;
    let mut related = pid == w.pid || lineage.linked(pid, w.pid);
    let Ok(walker) = (unsafe { a.RawViewWalker() }) else { return false };
    let mut current = node.clone();
    let started = std::time::Instant::now();
    for _ in 0..32 {
        if started.elapsed() > std::time::Duration::from_millis(750) || !non_password(&current) { return false; }
        if matches!(unsafe { a.CompareElements(&current, root) }, Ok(v) if v.as_bool()) {
            return related && process_birth(w.pid) == Some(w.created);
        }
        if let Ok(h) = unsafe { current.CurrentNativeWindowHandle() } {
            if !h.0.is_null() {
                if h != hwnd(w.id) && (!unsafe { IsChild(hwnd(w.id), h) }.as_bool() || unsafe { GetAncestor(h, GA_ROOT) } != hwnd(w.id)) {
                    return false;
                }
                let mut host_pid = 0;
                if unsafe { GetWindowThreadProcessId(h, Some(&mut host_pid)) } == 0 { return false; }
                // A real, currently embedded child HWND is a second ownership
                // proof for externally brokered WebView hosts.
                if h != hwnd(w.id) && host_pid != 0 && (pid == host_pid || lineage.linked(pid, host_pid)) {
                    related = true;
                }
            }
        }
        let Ok(parent) = (unsafe { walker.GetParentElement(&current) }) else { return false };
        current = parent;
    }
    false
}
fn keyboard_kind_allowed(kind: i32, text_capable: bool, foreign: bool) -> bool {
    // Never infer safety of an opaque renderer container from visual appearance.
    // A custom editor must expose a text/value provider or edit/document role.
    !foreign || matches!(kind, 50000|50002|50003|50004|50005|50007|50011|50013|50016|50019|50024|50030) || (kind == 50025 && text_capable)
}
fn tree_nodes(
    w: &WindowIdentity,
    a: &IUIAutomation,
) -> Result<Vec<(Element, IUIAutomationElement)>, CoreError> {
    let root = unsafe { a.ElementFromHandle(hwnd(w.id)) }
        .map_err(|_| fail("Window UI tree unavailable"))?;
    let walker =
        unsafe { a.ControlViewWalker() }.map_err(|_| fail("UI tree walker unavailable"))?;
    let start = std::time::Instant::now();
    let lineage = ProcessLineage::snapshot();
    let mut queue = std::collections::VecDeque::from([(root.clone(), 0u8, None)]);
    let mut out = Vec::new();
    while let Some((node, depth, parent)) = queue.pop_front() {
        if out.len() >= 80 || start.elapsed() > std::time::Duration::from_secs(2) {
            break;
        }
        let id = out.len() as u32;
        // Never read Value/Text patterns; suppress password nodes and descendants.
        let password = !non_password(&node);
        let pid = unsafe { node.CurrentProcessId() }.ok().filter(|p| *p > 0).map(|p| p as u32);
        let provider = pid.and_then(|pid| process_birth(pid).map(|created| (pid, created)));
        let same = provider.is_some_and(|(pid,birth)| (pid == w.pid && birth == w.created) || (!password && pid != w.pid && verified_element(a, &root, &node, w, &lineage)));
        let bounds = unsafe { node.CurrentBoundingRectangle() }
            .ok()
            .map(|r| [r.left, r.top, r.right, r.bottom]);
        let enabled = unsafe { node.CurrentIsEnabled() }
            .map(|v| v.as_bool())
            .unwrap_or(false);
        let visible = unsafe { node.CurrentIsOffscreen() }
            .map(|v| !v.as_bool())
            .unwrap_or(false);
        let name = if password || !same {
            String::new()
        } else {
            unsafe { node.CurrentName() }
                .map(|v| v.to_string().chars().take(160).collect())
                .unwrap_or_default()
        };
        let control_type = unsafe { node.CurrentControlType() }
            .map(|v| v.0)
            .unwrap_or(0);
        let role = match control_type {
            50000 => "button",
            50001 => "calendar",
            50002 => "checkbox",
            50003 => "combo_box",
            50004 => "edit",
            50005 => "hyperlink",
            50006 => "image",
            50007 => "list_item",
            50008 => "list",
            50009 => "menu",
            50010 => "menu_bar",
            50011 => "menu_item",
            50013 => "radio_button",
            50016 => "spinner",
            50018 => "tab",
            50019 => "tab_item",
            50020 => "text",
            50021 => "toolbar",
            50023 => "tree",
            50024 => "tree_item",
            50025 => "custom",
            50026 => "group",
            50028 => "data_grid",
            50029 => "data_item",
            50030 => "document",
            50032 => "window",
            50033 => "pane",
            _ => "other",
        };
        let (automation_id, class_name, patterns, runtime_id) = if !password
            && same
            && enabled
            && visible
        {
            let id = unsafe { node.CurrentAutomationId() }
                .map(|v| v.to_string())
                .unwrap_or_default();
            let class = unsafe { node.CurrentClassName() }
                .map(|v| v.to_string())
                .unwrap_or_default();
            let mut patterns = Vec::new();
            if start.elapsed() < std::time::Duration::from_secs(2) {
                if matches!(role, "button" | "hyperlink" | "menu_item")
                    && unsafe {
                        node.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    }
                    .is_ok()
                {
                    patterns.push("invoke_element");
                }
                if matches!(role, "edit" | "document" | "custom")
                    && unsafe {
                        node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    }
                    .is_ok_and(|p| matches!(unsafe{p.CurrentIsReadOnly()},Ok(v) if !v.as_bool()))
                {
                    patterns.push("set_value");
                }
                if matches!(role, "checkbox" | "button" | "menu_item")
                    && unsafe {
                        node.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    }
                    .is_ok()
                {
                    patterns.push("set_checked");
                }
                if matches!(
                    role,
                    "list_item" | "tab_item" | "radio_button" | "tree_item" | "data_item"
                ) && unsafe {
                    node.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    )
                }
                .is_ok()
                {
                    patterns.push("select_element");
                }
                if matches!(role, "combo_box" | "tree_item" | "menu_item")
                    && unsafe {
                        node.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        )
                    }
                    .is_ok()
                {
                    patterns.push("set_expanded");
                }
            }
            let runtime = runtime_id(&node);
            if runtime.is_empty() {
                patterns.clear();
            }
            (id, class, patterns, runtime)
        } else {
            (String::new(), String::new(), Vec::new(), Vec::new())
        };
        let checked = if patterns.contains(&"set_checked") {
            unsafe {
                node.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.CurrentToggleState())
            }
            .ok()
            .map(|s| {
                if s == ToggleState_On {
                    "on"
                } else if s == ToggleState_Off {
                    "off"
                } else {
                    "indeterminate"
                }
            })
        } else {
            None
        };
        let selected = if patterns.contains(&"select_element") {
            unsafe {
                node.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
                .and_then(|p| p.CurrentIsSelected())
            }
            .ok()
            .map(|v| v.as_bool())
        } else {
            None
        };
        let expanded = if patterns.contains(&"set_expanded") {
            unsafe {
                node.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                    UIA_ExpandCollapsePatternId,
                )
                .and_then(|p| p.CurrentExpandCollapseState())
            }
            .ok()
            .map(|s| {
                if s == ExpandCollapseState_Expanded {
                    "expanded"
                } else if s == ExpandCollapseState_Collapsed {
                    "collapsed"
                } else if s == ExpandCollapseState_LeafNode {
                    "leaf"
                } else {
                    "partially_expanded"
                }
            })
        } else {
            None
        };
        out.push((
            Element {
                id,
                parent,
                depth,
                name,
                control_type,
                role,
                bounds,
                enabled: enabled && same && !password,
                visible: visible && same && !password,
                automation_id,
                class_name,
                patterns,
                runtime_id,
                provider,
                checked,
                selected,
                expanded,
            },
            node.clone(),
        ));
        if depth < 14 && !password && same {
            let mut child = unsafe { walker.GetFirstChildElement(&node) }.ok();
            while let Some(c) = child {
                if queue.len() + out.len() >= 80
                    || start.elapsed() > std::time::Duration::from_secs(2)
                {
                    break;
                }
                child = unsafe { walker.GetNextSiblingElement(&c) }.ok();
                queue.push_back((c, depth + 1, Some(id)));
            }
        }
    }
    Ok(out)
}
// COM objects are prepared and executed on the same blocking worker thread.
// Drop order keeps the COM apartment initialized until all interfaces are released.
enum SemanticPattern {
    Invoke(IUIAutomationInvokePattern),
    Value(IUIAutomationValuePattern, windows::core::BSTR),
    Checked(IUIAutomationTogglePattern, bool),
    Select(IUIAutomationSelectionItemPattern),
    Expanded(IUIAutomationExpandCollapsePattern, bool),
}
pub struct PreparedSemantic {
    pattern: SemanticPattern,
    node: IUIAutomationElement,
    expected: Element,
    automation: IUIAutomation,
    _com: ComGuard,
}
impl PreparedSemantic {
    pub fn execute(
        self,
        w: &WindowIdentity,
        points: &[(i32, i32)],
        admit: impl FnOnce() -> Result<(), CoreError>,
    ) -> Result<bool, CoreError> {
        if identity(w.id)? != *w || !foreground(w) || !no_held_input() {
            return Err(fail("Window or user input changed; observe again"));
        }
        for &(x, y) in points {
            checked_point(w, x, y)?;
        }
        if !non_password(&self.node)
            || !matches!(unsafe{self.node.CurrentIsEnabled()},Ok(v) if v.as_bool())
            || !matches!(unsafe{self.node.CurrentIsOffscreen()},Ok(v) if !v.as_bool())
            || !verified_element(&self.automation, &unsafe { self.automation.ElementFromHandle(hwnd(w.id)) }.map_err(|_| fail("Window UI tree unavailable"))?, &self.node, w, &ProcessLineage::snapshot())
            || unsafe { self.node.CurrentProcessId() }.ok().filter(|p| *p > 0).and_then(|p| process_birth(p as u32).map(|birth| (p as u32,birth))) != self.expected.provider
        {
            return Err(fail("Element no longer actionable"));
        }
        if runtime_id(&self.node) != self.expected.runtime_id
            || unsafe { self.node.CurrentBoundingRectangle() }
                .ok()
                .map(|r| [r.left, r.top, r.right, r.bottom])
                != self.expected.bounds
        {
            return Err(fail("Element identity or bounds changed; observe again"));
        }
        // All provider queries happen before final admission where possible.
        let operation = self.pattern.should_apply()?;
        // Check the actual UIA hit target or its ancestor, not only HWND.
        for &(x, y) in points {
            if !hit_matches(&self.automation, x, y, &self.expected.runtime_id) {
                return Err(fail("Element is covered or changed; observe again"));
            }
        }
        if identity(w.id)? != *w || !foreground(w) || !no_held_input() {
            return Err(fail("Window changed during semantic preparation"));
        }
        for &(x, y) in points {
            checked_point(w, x, y)?;
        }
        admit()?;
        if !operation {
            return Ok(false);
        }
        self.pattern.apply()?;
        Ok(true)
    }
}
impl SemanticPattern {
    fn should_apply(&self) -> Result<bool, CoreError> {
        Ok(match self {
            SemanticPattern::Value(p, _) => {
                if !matches!(unsafe{p.CurrentIsReadOnly()},Ok(v) if !v.as_bool()) {
                    return Err(fail("Element is read-only"));
                }
                true
            }
            SemanticPattern::Checked(p, want) => {
                let state = unsafe { p.CurrentToggleState() }
                    .map_err(|_| fail("Toggle state unavailable"))?;
                if state == ToggleState_Indeterminate {
                    return Err(fail("Indeterminate toggle; inspect manually"));
                }
                (state == ToggleState_On) != *want
            }
            SemanticPattern::Select(p) => !unsafe { p.CurrentIsSelected() }
                .map_err(|_| fail("Selection state unavailable"))?
                .as_bool(),
            SemanticPattern::Expanded(p, want) => {
                let state = unsafe { p.CurrentExpandCollapseState() }
                    .map_err(|_| fail("Expansion state unavailable"))?;
                if state == ExpandCollapseState_LeafNode {
                    return Err(fail("Leaf element cannot expand"));
                }
                if *want {
                    state != ExpandCollapseState_Expanded
                } else {
                    state != ExpandCollapseState_Collapsed
                }
            }
            SemanticPattern::Invoke(_) => true,
        })
    }
    fn apply(&self) -> Result<(), CoreError> {
        unsafe{match self{
            SemanticPattern::Invoke(p)=>p.Invoke(),
            SemanticPattern::Value(p,v)=>p.SetValue(v),
            SemanticPattern::Checked(p,_)=>p.Toggle(),
            SemanticPattern::Select(p)=>p.Select(),
            SemanticPattern::Expanded(p,want)=>if *want{p.Expand()}else{p.Collapse()},
        }}.map_err(|_|fail("UI Automation provider rejected or timed out; outcome may be uncertain. Observe before retry."))
    }
}
fn hit_matches(a: &IUIAutomation, x: i32, y: i32, want: &[i32]) -> bool {
    if want.is_empty() {
        return false;
    }
    let Ok(walker) = (unsafe { a.RawViewWalker() }) else {
        return false;
    };
    let mut node = unsafe { a.ElementFromPoint(POINT { x, y }) }.ok();
    for _ in 0..12 {
        let Some(n) = node else {
            return false;
        };
        if runtime_id(&n) == want {
            return true;
        }
        node = unsafe { walker.GetParentElement(&n) }.ok();
    }
    false
}
fn resolve_pattern(
    node: &IUIAutomationElement,
    action: &Action,
) -> Result<SemanticPattern, CoreError> {
    unsafe {
        match action {
            Action::InvokeElement { .. } => node
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .map(SemanticPattern::Invoke),
            Action::SetValue { value, .. } => node
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .map(|p| SemanticPattern::Value(p, windows::core::BSTR::from(value.as_str()))),
            Action::SetChecked { checked, .. } => node
                .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                .map(|p| SemanticPattern::Checked(p, *checked)),
            Action::SelectElement { .. } => node
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
                .map(SemanticPattern::Select),
            Action::SetExpanded { expanded, .. } => node
                .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                    UIA_ExpandCollapsePatternId,
                )
                .map(|p| SemanticPattern::Expanded(p, *expanded)),
            _ => return Err(fail("Not a semantic action")),
        }
    }
    .map_err(|_| fail("Element does not support requested UI Automation pattern"))
}
pub fn prepare_semantic(
    w: &WindowIdentity,
    old: &Element,
    action: &Action,
    points: &[(i32, i32)],
) -> Result<PreparedSemantic, CoreError> {
    if !foreground(w) || !no_held_input() {
        return Err(fail(
            "Approved window must be foreground and user input released",
        ));
    }
    for &(x, y) in points {
        checked_point(w, x, y)?;
    }
    if !old.patterns.contains(&action.label()) {
        return Err(fail("Pattern not advertised by observed element"));
    }
    let com = ComGuard::enter()?;
    let a = automation()?;
    let mut matches = tree_nodes(w, &a)?.into_iter().filter(|(e, _)| {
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
            && e.patterns.contains(&action.label())
    });
    let (_, node) = matches
        .next()
        .ok_or_else(|| fail("Element changed; observe again"))?;
    if matches.next().is_some() {
        return Err(fail("Element identity ambiguous; observe again"));
    }
    let pattern = resolve_pattern(&node, action)?;
    Ok(PreparedSemantic {
        pattern,
        node,
        expected: old.clone(),
        automation: a,
        _com: com,
    })
}
fn text_provider(node: &IUIAutomationElement) -> bool {
    unsafe { node.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.is_ok()
        || unsafe { node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }.is_ok()
        || unsafe { node.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId) }
            .is_ok_and(|p| unsafe { p.CurrentRole() }.ok() == Some(ROLE_SYSTEM_TEXT))
}
fn focused_descendant(
    a: &IUIAutomation, root: &IUIAutomationElement, start: &IUIAutomationElement,
    w: &WindowIdentity, lineage: &ProcessLineage,
) -> Result<IUIAutomationElement, CoreError> {
    let walker = unsafe { a.RawViewWalker() }.map_err(|_| fail("Raw UIA focus tree unavailable"))?;
    let mut queue = std::collections::VecDeque::from([(start.clone(),0u8)]);
    let mut candidates = Vec::new();
    let started = std::time::Instant::now();
    let mut visited=0;
    while let Some((node,depth))=queue.pop_front() {
        visited+=1;
        if visited>64 || started.elapsed()>std::time::Duration::from_millis(750) {
            return Err(fail("Raw focus tree exceeds verification budget"));
        }
        let has_focus = unsafe { node.CurrentHasKeyboardFocus() }.ok().is_some_and(|v|v.as_bool());
        if has_focus {
            if !non_password(&node) { return Err(fail("Focused control is protected or its password status is unavailable")); }
            let kind=unsafe { node.CurrentControlType() }.ok().map(|v|v.0).unwrap_or(0);
            if keyboard_kind_allowed(kind,text_provider(&node),true) {
                if !verified_element(a,root,&node,w,lineage) {
                    return Err(fail("Raw focused control is outside the verified provider tree"));
                }
                candidates.push(node.clone());
                if candidates.len()>1 { return Err(fail("Ambiguous raw UIA keyboard focus")); }
            }
        }
        let mut child=unsafe { walker.GetFirstChildElement(&node) }.ok();
        if depth>=10 && child.is_some() { return Err(fail("Raw focus tree exceeds verification depth")); }
        while let Some(c)=child {
            if queue.len()+visited>=64 { return Err(fail("Raw focus tree exceeds verification budget")); }
            child=unsafe { walker.GetNextSiblingElement(&c) }.ok();
            queue.push_back((c,depth+1));
        }
    }
    candidates.pop().ok_or_else(||fail("Focused renderer does not expose a verifiable non-password control"))
}
pub fn focused_signature(
    w: &WindowIdentity,
) -> Result<crate::computer_use::FocusIdentity, CoreError> {
    let _com = ComGuard::enter()?;
    let a = automation()?;
    let mut e = unsafe { a.GetFocusedElement() }.map_err(|_| fail("Cannot verify keyboard focus"))?;
    if !foreground(w) || !non_password(&e) {
        return Err(fail("Keyboard focus is not verified as active non-password content"));
    }
    let root = unsafe { a.ElementFromHandle(hwnd(w.id)) }.map_err(|_| fail("Window UI tree unavailable"))?;
    let lineage = ProcessLineage::snapshot();
    if !verified_element(&a, &root, &e, w, &lineage) {
        return Err(fail("Focused provider is not verified as part of the approved window"));
    }
    // Verify the OS keyboard-focus HWND as well as the UIA logical focus.
    let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    if unsafe { GetGUIThreadInfo(0, &mut gui) }.is_err()
        || gui.hwndFocus.0.is_null()
        || (gui.hwndFocus != hwnd(w.id) && unsafe { GetAncestor(gui.hwndFocus, GA_ROOT) } != hwnd(w.id)) {
        return Err(fail("Native keyboard focus is outside the approved window"));
    }
    let mut native_pid=0;
    if unsafe { GetWindowThreadProcessId(gui.hwndFocus,Some(&mut native_pid)) } == 0 {
        return Err(fail("Native focus process unavailable"));
    }
    let direct_pid = unsafe { e.CurrentProcessId() }.ok().filter(|p|*p>0).map(|p|p as u32).ok_or_else(||fail("Focused provider PID unavailable"))?;
    let direct_kind=unsafe { e.CurrentControlType() }.ok().map(|v|v.0).unwrap_or(0);
    let direct_focus=matches!(unsafe { e.CurrentHasKeyboardFocus() },Ok(v) if v.as_bool());
    if !direct_focus || !keyboard_kind_allowed(direct_kind,text_provider(&e),direct_pid!=w.pid || native_pid!=w.pid) {
        e=focused_descendant(&a,&root,&e,w,&lineage)?;
    }
    let pid = unsafe { e.CurrentProcessId() }.ok().filter(|p| *p > 0).map(|p| p as u32).ok_or_else(|| fail("Focused provider PID unavailable"))?;
    let birth = process_birth(pid).ok_or_else(|| fail("Focused provider identity unavailable"))?;
    if !non_password(&e) || !matches!(unsafe { e.CurrentHasKeyboardFocus() },Ok(v) if v.as_bool()) {
        return Err(fail("Keyboard focus changed or is protected"));
    }
    let r = unsafe { e.CurrentBoundingRectangle() }
        .map_err(|_| fail("Focused element has no bounds"))?;
    let kind = unsafe { e.CurrentControlType() }
        .map_err(|_| fail("Focused element type unavailable"))?.0;
    if !keyboard_kind_allowed(kind,text_provider(&e),pid!=w.pid || native_pid!=w.pid) {
        return Err(fail("Focused renderer does not expose a verifiable non-password control"));
    }
    let id = unsafe { e.CurrentAutomationId() }
        .map_err(|_| fail("Focused element identity unavailable"))?
        .to_string();
    let class = unsafe { e.CurrentClassName() }
        .map_err(|_| fail("Focused element class unavailable"))?
        .to_string();
    let g = &w.geometry;
    if r.right <= r.left
        || r.bottom <= r.top
        || r.left < g.x
        || r.top < g.y
        || i64::from(r.right) > i64::from(g.x) + i64::from(g.width)
        || i64::from(r.bottom) > i64::from(g.y) + i64::from(g.height)
    {
        return Err(fail("Focused element outside approved window"));
    }
    let runtime_id = runtime_id(&e);
    if runtime_id.is_empty() {
        return Err(fail("Focused element has no stable runtime identity"));
    }
    Ok(crate::computer_use::FocusIdentity {
        kind,
        id,
        class,
        bounds: [r.left, r.top, r.right, r.bottom],
        runtime_id,
        provider: (pid, birth),
    })
}
pub(crate) fn check_keyboard(
    w: &WindowIdentity,
    expected: Option<&crate::computer_use::FocusIdentity>,
) -> Result<(), CoreError> {
    let actual = focused_signature(w)?;
    if expected != Some(&actual) {
        return Err(fail("Keyboard focus changed; observe again"));
    }
    Ok(())
}
// Preparation is separate from the final guarded submission so slow UIA calls
// never hold the session/revocation lock. Each action is one bounded input batch.
pub fn prepare(
    w: &WindowIdentity,
    action: &Action,
    points: &[(i32, i32)],
    expected_focus: Option<&crate::computer_use::FocusIdentity>,
) -> Result<Vec<INPUT>, CoreError> {
    if !foreground(w) {
        return Err(fail(
            "Approved window is not foreground; focus and observe again",
        ));
    }
    if !no_held_input() {
        return Err(fail(
            "User input is held; release keys/buttons before retrying",
        ));
    }
    let mut result = Vec::new();
    let point = |i: usize| checked_point(w, points[i].0, points[i].1);
    match action {
        Action::Move { .. } => {
            let (x, y) = point(0)?;
            result.push(movement(x, y));
        }
        Action::Click { .. } | Action::ClickElement { .. } | Action::DoubleClick { .. } => {
            let (x, y) = point(0)?;
            result.push(movement(x, y));
            let (down, up) = button_flags(match action {
                Action::Click { button, .. } => *button,
                _ => MouseButton::Left,
            });
            for _ in 0..if matches!(action, Action::DoubleClick { .. }) {
                2
            } else {
                1
            } {
                result.push(mouse(0, 0, down, 0));
                result.push(mouse(0, 0, up, 0));
            }
        }
        Action::Drag { .. } => {
            let (x, y) = point(0)?;
            let (a, b) = point(1)?;
            for t in 1..8i64 {
                let interp =
                    |a: i32, b: i32| ((i64::from(a) * (8 - t) + i64::from(b) * t) / 8) as i32;
                checked_point(
                    w,
                    interp(points[0].0, points[1].0),
                    interp(points[0].1, points[1].1),
                )?;
            }
            result.extend([
                movement(x, y),
                mouse(0, 0, MOUSEEVENTF_LEFTDOWN, 0),
                movement(a, b),
                mouse(0, 0, MOUSEEVENTF_LEFTUP, 0),
            ]);
        }
        Action::Scroll {
            vertical,
            horizontal,
            ..
        } => {
            let (x, y) = point(0)?;
            result.push(movement(x, y));
            if *vertical != 0 {
                result.push(mouse(0, 0, MOUSEEVENTF_WHEEL, (*vertical * 120) as u32));
            }
            if *horizontal != 0 {
                result.push(mouse(0, 0, MOUSEEVENTF_HWHEEL, (*horizontal * 120) as u32));
            }
        }
        Action::Type { text } => {
            check_keyboard(w, expected_focus)?;
            for c in text.encode_utf16() {
                result.push(key(0, c, KEYEVENTF_UNICODE));
                result.push(key(0, c, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }
        Action::Keypress { key: k } => {
            check_keyboard(w, expected_focus)?;
            if let Some(ch) = k.strip_prefix("ctrl+") {
                let vk = match ch {
                    "a" => 0x41,
                    "f" => 0x46,
                    "z" => 0x5a,
                    "y" => 0x59,
                    "s" => 0x53,
                    _ => return Err(fail("Unsupported shortcut")),
                };
                result.extend([
                    key(VK_CONTROL.0, 0, KEYBD_EVENT_FLAGS(0)),
                    key(vk, 0, KEYBD_EVENT_FLAGS(0)),
                    key(vk, 0, KEYEVENTF_KEYUP),
                    key(VK_CONTROL.0, 0, KEYEVENTF_KEYUP),
                ]);
                return Ok(result);
            }
            let vk = match k.as_str() {
                "tab" => VK_TAB,
                "enter" => VK_RETURN,
                "escape" => VK_ESCAPE,
                "backspace" => VK_BACK,
                "delete" => VK_DELETE,
                "left" => VK_LEFT,
                "right" => VK_RIGHT,
                "up" => VK_UP,
                "down" => VK_DOWN,
                "home" => VK_HOME,
                "end" => VK_END,
                "page_up" => VK_PRIOR,
                "page_down" => VK_NEXT,
                "space" => VK_SPACE,
                _ => return Err(fail("Unsupported key")),
            };
            let flag = if matches!(
                k.as_str(),
                "delete"
                    | "left"
                    | "right"
                    | "up"
                    | "down"
                    | "home"
                    | "end"
                    | "page_up"
                    | "page_down"
            ) {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            };
            result.extend([key(vk.0, 0, flag), key(vk.0, 0, flag | KEYEVENTF_KEYUP)]);
        }
        _ => return Err(fail("Action requires a different execution path")),
    }
    Ok(result)
}
pub fn submit(
    w: &WindowIdentity,
    inputs: &[INPUT],
    points: &[(i32, i32)],
) -> Result<(), CoreError> {
    if identity(w.id)? != *w || !foreground(w) || !no_held_input() {
        return Err(fail("Window/focus/user input changed; observe again"));
    }
    // Revalidate normalized absolute coordinates against the CURRENT desktop.
    // A monitor topology/DPI change must not redirect an already prepared input.
    let normalized = points
        .iter()
        .map(|&(x, y)| checked_point(w, x, y))
        .collect::<Result<Vec<_>, _>>()?;
    let moves = inputs
        .iter()
        .filter_map(|i| unsafe {
            if i.r#type == INPUT_MOUSE && i.Anonymous.mi.dwFlags.contains(MOUSEEVENTF_ABSOLUTE) {
                Some((i.Anonymous.mi.dx, i.Anonymous.mi.dy))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if moves != normalized {
        return Err(fail("Virtual desktop topology changed; observe again"));
    }
    // A popup or another window could have appeared along a drag path since
    // preparation. Recheck intermediate hit targets immediately before input.
    if let [start, end] = points {
        for t in 1..8i64 {
            let interp = |a: i32, b: i32| {
                ((i64::from(a) * (8 - t) + i64::from(b) * t) / 8) as i32
            };
            checked_point(w, interp(start.0, end.0), interp(start.1, end.1))?;
        }
    }
    if !foreground(w) || !no_held_input() {
        return Err(fail("Window/focus/user input changed; observe again"));
    }
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) } as usize;
    if n != inputs.len() {
        // Track accepted down/up pairs, releasing only events injected by this call.
        let mut held_keys: Vec<(u16, u16, KEYBD_EVENT_FLAGS)> = Vec::new();
        let mut held_mouse = Vec::new();
        for input in &inputs[..n.min(inputs.len())] {
            unsafe {
                if input.r#type == INPUT_KEYBOARD {
                    let k = input.Anonymous.ki;
                    if k.dwFlags.contains(KEYEVENTF_KEYUP) {
                        held_keys.retain(|(vk, scan, _)| *vk != k.wVk.0 || *scan != k.wScan);
                    } else {
                        held_keys.push((k.wVk.0, k.wScan, k.dwFlags));
                    }
                } else {
                    let m = input.Anonymous.mi;
                    for (down, up) in [
                        button_flags(MouseButton::Left),
                        button_flags(MouseButton::Right),
                        button_flags(MouseButton::Middle),
                    ] {
                        if m.dwFlags.contains(down) {
                            held_mouse.push(up);
                        }
                        if m.dwFlags.contains(up) {
                            held_mouse.retain(|f| *f != up);
                        }
                    }
                }
            }
        }
        let mut releases: Vec<INPUT> = held_keys
            .into_iter()
            .rev()
            .map(|(v, s, f)| key(v, s, f | KEYEVENTF_KEYUP))
            .collect();
        releases.extend(held_mouse.into_iter().map(|f| mouse(0, 0, f, 0)));
        if !releases.is_empty() {
            unsafe {
                SendInput(&releases, std::mem::size_of::<INPUT>() as i32);
            }
        }
        return Err(fail("Windows rejected all or part of input (possibly UIPI). Do not replay; observe the actual state."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Child, Command},
        time::{Duration, Instant},
    };
    struct Fixture(Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[test]
    fn process_lineage_rejects_unknown_reused_and_unrelated_pids() {
        let parents = std::collections::HashMap::from([(3,2),(2,1),(5,4),(6,2)]);
        let times = std::collections::HashMap::from([(1,10),(2,20),(3,30),(4,9),(5,40),(6,15)]);
        let birth = |p| times.get(&p).copied();
        assert!(lineage_matches(3,1,&parents,birth));
        assert!(lineage_matches(3,2,&parents,birth));
        assert!(!lineage_matches(5,1,&parents,birth));
        assert!(!lineage_matches(6,1,&parents,birth));
        assert!(!lineage_matches(99,1,&parents,birth));
    }
    #[test]
    fn renderer_keyboard_requires_specific_accessible_control() {
        assert!(keyboard_kind_allowed(50004,false,true));
        assert!(keyboard_kind_allowed(50030,false,true));
        assert!(keyboard_kind_allowed(50025,true,true));
        assert!(!keyboard_kind_allowed(50025,false,true));
        assert!(!keyboard_kind_allowed(50033,true,true));
        assert!(!keyboard_kind_allowed(50032,false,true));
        assert!(keyboard_kind_allowed(50032,false,false));
    }
    #[test]
    #[ignore = "Creates disposable WinForms/WPF test windows; read-only UI Automation"]
    fn read_only_uia_fixtures() {
        let _dpi = DpiGuard::enter().unwrap();
        let forms = r#"
Add-Type -AssemblyName System.Windows.Forms
$form=New-Object System.Windows.Forms.Form
$form.Text=$env:MCP_TEST_TITLE
$box=New-Object System.Windows.Forms.TextBox
$box.AccessibleName='Qualification input'
$button=New-Object System.Windows.Forms.Button
$button.Text='Qualification button'
$button.AccessibleName='Qualification button'
$button.Top=40
$form.Controls.Add($box)
$form.Controls.Add($button)
$password=New-Object System.Windows.Forms.TextBox
$password.AccessibleName='Qualification password'
$password.UseSystemPasswordChar=$true
$password.Top=80
$form.Controls.Add($password)
[void]$form.ShowDialog()
"#;
        let wpf = r#"
Add-Type -AssemblyName PresentationFramework
$window=New-Object System.Windows.Window
$window.Title=$env:MCP_TEST_TITLE
$window.Width=400
$window.Height=200
$panel=New-Object System.Windows.Controls.StackPanel
$box=New-Object System.Windows.Controls.TextBox
[System.Windows.Automation.AutomationProperties]::SetName($box,'Qualification input')
$button=New-Object System.Windows.Controls.Button
$button.Content='Qualification button'
[void]$panel.Children.Add($box)
[void]$panel.Children.Add($button)
$password=New-Object System.Windows.Controls.PasswordBox
[System.Windows.Automation.AutomationProperties]::SetName($password,'Qualification password')
[void]$panel.Children.Add($password)
$window.Content=$panel
[void]$window.ShowDialog()
"#;
        for (kind, script) in [("WinForms", forms), ("WPF", wpf)] {
            let title = format!("MCP read-only {} {:x}", kind, rand::random::<u64>());
            let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
            let fixture = Fixture(
                Command::new(exe)
                    .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
                    .env("MCP_TEST_TITLE", &title)
                    .creation_flags(0x08000000)
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(12);
            let w = loop {
                if let Ok(windows) = xcap::Window::all() {
                    if let Some(window) = windows.into_iter().find(|w| {
                        w.pid().ok() == Some(fixture.0.id())
                            && w.title().ok().as_deref() == Some(title.as_str())
                    }) {
                        if let Ok(id) = window.id() {
                            if let Ok(identity) = identity(id) {
                                break identity;
                            }
                        }
                    }
                }
                assert!(Instant::now() < deadline, "{kind} fixture did not appear");
                std::thread::sleep(Duration::from_millis(150));
            };
            let _com = ComGuard::enter().unwrap();
            let a = automation().unwrap();
            let root = unsafe { a.ElementFromHandle(hwnd(w.id)) }.unwrap();
            let nodes = tree_nodes(&w, &a).unwrap();
            let password = nodes.iter().find(|(_,n)| matches!(unsafe { n.CurrentIsPassword() },Ok(v) if v.as_bool())).expect("Password fixture must be present");
            assert!(password.0.name.is_empty() && password.0.patterns.is_empty() && !password.0.enabled && !password.0.visible);
            assert!(!verified_element(&a,&root,&password.1,&w,&ProcessLineage::snapshot()));
            let elements = nodes.into_iter().map(|(e,_)|e).collect::<Vec<_>>();
            assert!(
                elements
                    .iter()
                    .any(|e| e.role == "edit" && e.name == "Qualification input"),
                "{kind} edit control not found: {:?}",
                elements
            );
            assert!(
                elements
                    .iter()
                    .any(|e| e.role == "button" && e.name == "Qualification button"),
                "{kind} button not found: {:?}",
                elements
            );
            println!(
                "PASS real {kind} UIA control tree and password suppression ({} elements; no input injected)",
                elements.len()
            );
        }
    }
    #[test]
    #[ignore = "Opens an isolated Chromium fixture with fake editor and password; read-only UIA"]
    fn chromium_editor_and_password_fixture() {
        chromium_fixture(false);
    }
    #[test]
    #[ignore = "Isolated Chromium profile with explicit accessibility enabled; read-only UIA"]
    fn chromium_accessibility_enabled_fixture() {
        chromium_fixture(true);
    }
    fn chromium_fixture(force_accessibility: bool) {
        let _dpi = DpiGuard::enter().unwrap();
        let _com = ComGuard::enter().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let title = format!("MCP RC5 Chromium {:x}", rand::random::<u64>());
        let html = dir.path().join("fixture.html");
        std::fs::write(&html, format!(r#"<!doctype html><html><head><title>{title}</title></head><body>
<div role="textbox" aria-label="RC5 custom editor" contenteditable="true" autofocus>fixture</div>
<label for="pw">RC5 password fixture</label><input id="pw" type="password">
</body></html>"#)).unwrap();
        let exe = ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os)
            .flat_map(|p| { let p=std::path::PathBuf::from(p); [p.join("Google/Chrome/Application/chrome.exe"),p.join("Microsoft/Edge/Application/msedge.exe")] })
            .find(|p|p.is_file()).expect("Chromium browser not installed");
        let mut command=Command::new(exe);
        command.arg(format!("--user-data-dir={}",dir.path().join("profile").display()))
            .args(["--no-first-run","--no-default-browser-check","--disable-extensions","--disable-background-networking"]);
        // Explicitly enable accessibility only inside the disposable fixture.
        // Keep the default-mode test independent; this is not a production fix.
        if force_accessibility { command.arg("--force-renderer-accessibility"); }
        let _fixture = Fixture(command.arg(format!("--app={}",url::Url::from_file_path(&html).unwrap())).spawn().unwrap());
        let deadline = Instant::now()+Duration::from_secs(20);
        let a = automation().unwrap();
        let mut last = Vec::new();
        loop {
            if let Some(w) = xcap::Window::all().unwrap_or_default().into_iter()
                .find(|w|w.title().ok().is_some_and(|t|t.contains(&title)))
                .and_then(|w|w.id().ok()).and_then(|id|identity(id).ok()) {
                let root = unsafe { a.ElementFromHandle(hwnd(w.id)) }.unwrap();
                if let Ok(nodes) = tree_nodes(&w,&a) {
                    last = nodes.iter().map(|(e,n)| (e.role, e.name.starts_with("RC5"),e.visible,unsafe{n.CurrentProcessId()}.ok().is_some_and(|pid|pid!=w.pid as i32),unsafe{n.CurrentIsPassword()}.ok().map(|v|v.as_bool()))).collect();
                    let editor = nodes.iter().find(|(e,_)|e.name=="RC5 custom editor" && e.visible);
                    let password = nodes.iter().find(|(_,n)|matches!(unsafe{n.CurrentIsPassword()},Ok(v) if v.as_bool()));
                    if let (Some((editor,node)), Some((pw,pw_node))) = (editor,password) {
                        assert!(verified_element(&a,&root,node,&w,&ProcessLineage::snapshot()));
                        assert!(pw.name.is_empty() && pw.patterns.is_empty() && !pw.enabled && !pw.visible);
                        assert!(!verified_element(&a,&root,pw_node,&w,&ProcessLineage::snapshot()));
                        println!("PASS Chromium custom editor and password guard; foreign editor provider={}",editor.provider.is_some_and(|(pid,_)|pid!=w.pid));
                        return;
                    }
                }
            }
            assert!(Instant::now()<deadline,"Chromium fixture did not expose both verified editor and password via UIA; last nodes (role, fixture-name, visible, foreign, password): {last:?}");
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    #[test]
    #[ignore = "Read-only structural probe of installed Best Notepad and isolated VS Code; no real input"]
    fn installed_editor_accessibility_probe() {
        let _dpi = DpiGuard::enter().unwrap();
        let _com = ComGuard::enter().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("MCP-RC5-QA.txt");
        std::fs::write(&file,"").unwrap();
        let best_running = xcap::Window::all().unwrap_or_default().iter().any(|w|w.title().ok().as_deref()==Some("Best Notepad"));
        let _best_fixture = if best_running { None } else {
            let exe = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join("Best Notepad/best-notepad.exe");
            if exe.is_file() { Some(Fixture(Command::new(exe).spawn().unwrap())) } else { None }
        };
        let exe = ["LOCALAPPDATA","ProgramFiles"].iter().filter_map(std::env::var_os)
            .flat_map(|p| { let p=std::path::PathBuf::from(p); [p.join("Programs/Microsoft VS Code/Code.exe"),p.join("Microsoft VS Code/Code.exe")] })
            .find(|p|p.is_file()).expect("VS Code not installed");
        let _fixture = Fixture(Command::new(exe).args(["--new-window","--disable-extensions","--skip-welcome","--skip-release-notes"])
            .arg(format!("--user-data-dir={}",dir.path().join("profile").display()))
            .arg(format!("--extensions-dir={}",dir.path().join("extensions").display()))
            .arg(&file).spawn().unwrap());
        let deadline = Instant::now()+Duration::from_secs(25);
        let mut reports=std::collections::HashMap::new();
        loop {
            for window in xcap::Window::all().unwrap_or_default() {
                let Ok(title)=window.title() else {continue};
                let app=if title=="Best Notepad" {"Best Notepad"} else if title.contains("MCP-RC5-QA.txt") && title.contains("Visual Studio Code") {"VS Code"} else {continue};
                if reports.contains_key(app) {continue;}
                let Ok(id)=window.id() else {continue};
                let Ok(w)=identity(id) else {continue};
                let Ok(nodes)=tree(&w) else {continue};
                let edits=nodes.iter().filter(|e|e.visible&&matches!(e.role,"edit"|"document"|"custom")).count();
                let foreign=nodes.iter().filter(|e|e.visible&&e.provider.is_some_and(|(pid,_)|pid!=w.pid)).count();
                let focus=if foreground(&w){match focused_signature(&w){Ok(_)=>"verified".to_string(),Err(e)=>e.message}}else{"not foreground".to_string()};
                if edits>0 || Instant::now()+Duration::from_secs(3)>deadline {
                    reports.insert(app,(nodes.len(),edits,foreign,focus));
                }
            }
            if reports.len()==2 || Instant::now()>=deadline {break;}
            std::thread::sleep(Duration::from_millis(250));
        }
        for app in ["Best Notepad","VS Code"] {
            if let Some((nodes,edits,foreign,focus))=reports.get(app) {
                println!("{app}: UIA nodes={nodes}; editor-like controls={edits}; verified foreign controls={foreign}; keyboard={focus}");
            } else { println!("{app}: no eligible window observed"); }
        }
        assert!(reports.len()==2,"Both application windows must be observed for structural qualification");
        assert!(reports.values().all(|(_,edits,_,_)|*edits>0),"One or more installed apps did not expose an editor-like control; input is not qualified");
    }

    // Provider-level qualification, deliberately limited to our own newly
    // spawned fixture. This verifies real UIA behavior without injecting global
    // keyboard/mouse input or weakening the production foreground guard.
    #[test]
    #[ignore = "Creates a disposable WPF window and exercises its own UIA patterns"]
    fn real_semantic_provider_fixture() {
        let _dpi = DpiGuard::enter().unwrap();
        let _com = ComGuard::enter().unwrap();
        let title = format!("MCP semantic fixture {:x}", rand::random::<u64>());
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("invoked.txt");
        let script = r#"
Add-Type -AssemblyName PresentationFramework
$window=New-Object System.Windows.Window
$window.Title=$env:MCP_TEST_TITLE
$window.Width=450
$window.Height=480
$panel=New-Object System.Windows.Controls.StackPanel
$box=New-Object System.Windows.Controls.TextBox
[System.Windows.Automation.AutomationProperties]::SetName($box,'Fixture text')
$button=New-Object System.Windows.Controls.Button
$button.Content='Fixture invoke'
$button.Add_Click({[IO.File]::WriteAllText($env:MCP_TEST_MARKER,$box.Text)})
$check=New-Object System.Windows.Controls.CheckBox
$check.Content='Fixture checkbox'
$list=New-Object System.Windows.Controls.ListBox
$item=New-Object System.Windows.Controls.ListBoxItem
$item.Content='Fixture selection'
[void]$list.Items.Add($item)
$tree=New-Object System.Windows.Controls.TreeView
$parent=New-Object System.Windows.Controls.TreeViewItem
$parent.Header='Fixture expand'
$child=New-Object System.Windows.Controls.TreeViewItem
$child.Header='Fixture child'
[void]$parent.Items.Add($child)
[void]$tree.Items.Add($parent)
foreach($control in @($box,$button,$check,$list,$tree)){[void]$panel.Children.Add($control)}
$window.Content=$panel
[void]$window.ShowDialog()
"#;
        let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let fixture = Fixture(
            Command::new(exe)
                .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
                .env("MCP_TEST_TITLE", &title)
                .env("MCP_TEST_MARKER", &marker)
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(12);
        let w = loop {
            if let Ok(windows) = xcap::Window::all() {
                if let Some(window) = windows.into_iter().find(|w| {
                    w.pid().ok() == Some(fixture.0.id())
                        && w.title().ok().as_deref() == Some(title.as_str())
                }) {
                    if let Ok(id) = window.id() {
                        if let Ok(w) = identity(id) {
                            break w;
                        }
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "WPF semantic fixture did not appear"
            );
            std::thread::sleep(Duration::from_millis(150));
        };
        let a = automation().unwrap();
        let find = |name: &str, pattern: &str| {
            let nodes = tree_nodes(&w, &a).unwrap();
            let matches = nodes
                .into_iter()
                .filter(|(e, _)| e.name == name && e.patterns.contains(&pattern))
                .collect::<Vec<_>>();
            assert_eq!(
                matches.len(),
                1,
                "Fixture pattern {pattern} for {name} not uniquely available"
            );
            matches.into_iter().next().unwrap()
        };
        let (e, node) = find("Fixture text", "set_value");
        let p = resolve_pattern(
            &node,
            &Action::SetValue {
                element_id: e.id,
                value: "Kiểm thử UIA 123".into(),
            },
        )
        .unwrap();
        p.apply().unwrap();
        let (e, node) = find("Fixture invoke", "invoke_element");
        resolve_pattern(&node, &Action::InvokeElement { element_id: e.id })
            .unwrap()
            .apply()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(value) = std::fs::read_to_string(&marker) {
                assert_eq!(value, "Kiểm thử UIA 123");
                break;
            }
            assert!(Instant::now() < deadline, "Fixture invoke callback missing");
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("PASS real ValuePattern + InvokePattern (Unicode value verified by callback)");
        let (e, node) = find("Fixture checkbox", "set_checked");
        assert_eq!(e.checked, Some("off"));
        resolve_pattern(
            &node,
            &Action::SetChecked {
                element_id: e.id,
                checked: true,
            },
        )
        .unwrap()
        .apply()
        .unwrap();
        assert_eq!(
            find("Fixture checkbox", "set_checked").0.checked,
            Some("on")
        );
        let (e, node) = find("Fixture checkbox", "set_checked");
        assert!(!resolve_pattern(
            &node,
            &Action::SetChecked {
                element_id: e.id,
                checked: true
            }
        )
        .unwrap()
        .should_apply()
        .unwrap());
        println!("PASS real TogglePattern + already-satisfied guard");
        let (e, node) = find("Fixture selection", "select_element");
        resolve_pattern(&node, &Action::SelectElement { element_id: e.id })
            .unwrap()
            .apply()
            .unwrap();
        assert_eq!(
            find("Fixture selection", "select_element").0.selected,
            Some(true)
        );
        let (e, node) = find("Fixture selection", "select_element");
        assert!(
            !resolve_pattern(&node, &Action::SelectElement { element_id: e.id })
                .unwrap()
                .should_apply()
                .unwrap()
        );
        println!("PASS real SelectionItemPattern + already-satisfied guard");
        let (e, node) = find("Fixture expand", "set_expanded");
        resolve_pattern(
            &node,
            &Action::SetExpanded {
                element_id: e.id,
                expanded: true,
            },
        )
        .unwrap()
        .apply()
        .unwrap();
        let (e, node) = find("Fixture expand", "set_expanded");
        assert_eq!(e.expanded, Some("expanded"));
        resolve_pattern(
            &node,
            &Action::SetExpanded {
                element_id: e.id,
                expanded: false,
            },
        )
        .unwrap()
        .apply()
        .unwrap();
        assert_eq!(
            find("Fixture expand", "set_expanded").0.expanded,
            Some("collapsed")
        );
        let (e, node) = find("Fixture expand", "set_expanded");
        assert!(!resolve_pattern(
            &node,
            &Action::SetExpanded {
                element_id: e.id,
                expanded: false
            }
        )
        .unwrap()
        .should_apply()
        .unwrap());
        println!("PASS real ExpandCollapsePattern + already-satisfied guard");
    }
}
