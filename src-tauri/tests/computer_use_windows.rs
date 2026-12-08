//! Interactive qualification is opt-in. Uses ONLY a newly created test window,
//! no existing document, application state, credentials or production settings.
#![cfg(windows)]
use local_workspace_mcp_manager::{
    computer_use::{Action, ActionArgs, ComputerUse},
    screen_capture::SystemScreenCaptureProvider,
    settings::{AgentPolicyState, AppSettings},
};
use std::{
    os::windows::process::CommandExt,
    process::{Child, Command},
    sync::atomic::AtomicBool,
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
#[ignore = "Requires an interactive Windows desktop; opens and controls a disposable test window only"]
fn winforms_real_window_click_type_and_verify() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("value.txt");
    let title = format!("MCP test fixture {:x}", rand::random::<u64>());
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()
$form=New-Object System.Windows.Forms.Form
$form.Text=$env:MCP_TEST_TITLE
$form.Size=New-Object System.Drawing.Size(530,260)
$form.StartPosition='CenterScreen'
$box=New-Object System.Windows.Forms.TextBox
$box.AccessibleName='Qualification input'
$box.Location=New-Object System.Drawing.Point(30,30)
$box.Size=New-Object System.Drawing.Size(440,30)
$button=New-Object System.Windows.Forms.Button
$button.Text='Record test value'
$button.AccessibleName='Record test value'
$button.Location=New-Object System.Drawing.Point(30,90)
$button.Size=New-Object System.Drawing.Size(220,45)
$button.Add_Click({[IO.File]::WriteAllText($env:MCP_TEST_MARKER,$box.Text)})
$form.Controls.Add($box)
$form.Controls.Add($button)
$form.Add_Shown({$form.Activate();$box.Focus()})
[void]$form.ShowDialog()
"#;
    let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let _fixture = Fixture(
        Command::new(exe)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
            .env("MCP_TEST_TITLE", &title)
            .env("MCP_TEST_MARKER", &marker)
            .creation_flags(0x08000000)
            .spawn()
            .unwrap(),
    );
    let core = lc_core::CoreServices::open(&dir.path().join("test.db")).unwrap();
    let policy = AgentPolicyState::from_settings(&AppSettings {
        screen_capture_enabled: true,
        ..Default::default()
    });
    let control = ComputerUse::default();
    let provider = SystemScreenCaptureProvider;
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(12);
    let target = loop {
        if let Ok(windows) = control.list_windows(&core, &policy) {
            if let Some(w) = windows.into_iter().find(|w| w.name == title) {
                break w;
            }
        }
        assert!(
            Instant::now() < deadline,
            "Disposable fixture did not appear"
        );
        std::thread::sleep(Duration::from_millis(250));
    };
    control
        .start(&core, &policy, &target.id, control.generation())
        .unwrap();
    control.focus(&core, &policy, &cancel).unwrap();
    let (frame, png) = control.observe(&core, &policy, &provider, None).unwrap();
    assert!(!png.is_empty() && frame.ui_tree_available);
    let input = frame
        .elements
        .iter()
        .find(|e| e.name == "Qualification input" && e.enabled && e.visible)
        .expect("UIA textbox");
    let first = ActionArgs {
        session_id: frame.session_id.clone(),
        observation_id: frame.observation_id.clone(),
        action: Action::ClickElement {
            element_id: input.id,
        },
    };
    control
        .action(&core, &policy, &provider, first, &cancel)
        .unwrap();
    let replay = ActionArgs {
        session_id: frame.session_id.clone(),
        observation_id: frame.observation_id.clone(),
        action: Action::Move { x: 0, y: 0 },
    };
    assert!(
        control
            .action(&core, &policy, &provider, replay, &cancel)
            .is_err(),
        "Observation must be single-use"
    );
    std::thread::sleep(Duration::from_millis(200));
    let (frame, _) = control.observe(&core, &policy, &provider, None).unwrap();
    assert!(frame.keyboard_ready, "Focus must be verified before typing");
    control
        .action(
            &core,
            &policy,
            &provider,
            ActionArgs {
                session_id: frame.session_id,
                observation_id: frame.observation_id,
                action: Action::Type {
                    text: "MCP kiểm thử 123".into(),
                },
            },
            &cancel,
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(250));
    let (frame, _) = control.observe(&core, &policy, &provider, None).unwrap();
    let button = frame
        .elements
        .iter()
        .find(|e| e.name == "Record test value" && e.enabled && e.visible)
        .expect("UIA button");
    control
        .action(
            &core,
            &policy,
            &provider,
            ActionArgs {
                session_id: frame.session_id,
                observation_id: frame.observation_id,
                action: Action::ClickElement {
                    element_id: button.id,
                },
            },
            &cancel,
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(value) = std::fs::read_to_string(&marker) {
            assert_eq!(value, "MCP kiểm thử 123");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "WinForms callback did not record the value"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    control.stop();
    assert!(!control.status().active);
    assert!(control.observe(&core, &policy, &provider, None).is_err());
    println!("PASS real WinForms UIA tree, screenshot, semantic click, Unicode input, one-use frame, button callback and revocation");
}
