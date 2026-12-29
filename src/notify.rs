//! A desktop notification when a batch that took a while ends: a WinRT toast through PowerShell
//! (fire and forget on its own thread), with our own app id written to HKCU once per user so
//! Windows shows the app's name instead of PowerShell's.

/// How long a batch has to run before its end is worth a notification.
pub const LONG: std::time::Duration = std::time::Duration::from_secs(3);

#[cfg(windows)]
const APP_ID: &str = "PhamNoah.RustyConverter";

pub fn toast(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || send(&title, &body));
}

#[cfg(windows)]
fn send(title: &str, body: &str) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    // (a GUI process that shells out must not flash a console)
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    ensure_app_id();
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "''")
    };
    let script = format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
         $x = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
         $t = $x.GetElementsByTagName('text'); $t.Item(0).AppendChild($x.CreateTextNode('{}')) | Out-Null; \
         $t.Item(1).AppendChild($x.CreateTextNode('{}')) | Out-Null; \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{APP_ID}').Show([Windows.UI.Notifications.ToastNotification]::new($x))",
        esc(title),
        esc(body),
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// The name and icon tied to our app id; written once per launch at most.
#[cfg(windows)]
fn ensure_app_id() {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::Once;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let key = format!(r"HKCU\Software\Classes\AppUserModelId\{APP_ID}");
        let reg = |value: &str, data: &str| {
            let _ = Command::new("reg")
                .args(["add", &key, "/v", value, "/t", "REG_SZ", "/d", data, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        };
        reg("DisplayName", "RustyConverter");
        if let Ok(exe) = std::env::current_exe() {
            reg("IconUri", &exe.display().to_string());
        }
    });
}

#[cfg(not(windows))]
fn send(_title: &str, _body: &str) {}
