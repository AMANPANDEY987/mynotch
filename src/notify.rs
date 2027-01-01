//! Checks for new Windows notifications every 3 seconds.
use std::{collections::HashSet, sync::Mutex, thread, time::Duration};
use windows::UI::Notifications::{
    KnownNotificationBindings, Management::UserNotificationListener, NotificationKinds,
    UserNotification,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const MESSAGE: u32 = WM_APP + 3;

#[derive(Clone)]
pub struct Toast {
    pub app: String,
    pub title: String,
    pub body: String,
}

static LATEST: Mutex<Option<Toast>> = Mutex::new(None);

pub fn current() -> Option<Toast> {
    LATEST.lock().ok().and_then(|t| t.clone())
}

pub fn clear() {
    if let Ok(mut t) = LATEST.lock() {
        *t = None;
    }
}

fn details(n: &UserNotification) -> windows::core::Result<Toast> {
    let app = n.AppInfo()
        .and_then(|a| a.DisplayInfo())
        .and_then(|d| d.DisplayName())
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "Notification".to_string());
    let binding = n.Notification()?.Visual()?
        .GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    let parts = binding.GetTextElements()?;
    let mut lines = Vec::new();
    for i in 0..parts.Size()? {
        lines.push(parts.GetAt(i)?.Text()?.to_string());
    }
    let mut lines = lines.into_iter();
    let title = lines.next().unwrap_or_default();
    let body = lines.collect::<Vec<_>>().join(" ");
    Ok(Toast { app, title, body })
}

pub fn start(hwnd: isize) {
    thread::spawn(move || {
        let mut seen: Option<HashSet<u32>> = None;
        loop {
            let list = UserNotificationListener::Current()
                .and_then(|l| l.GetNotificationsAsync(NotificationKinds::Toast))
                .and_then(|a| a.get());
            if let Ok(list) = list {
                let mut ids = HashSet::new();
                let mut newest = None;
                for i in 0..list.Size().unwrap_or(0) {
                    let Ok(n) = list.GetAt(i) else { continue };
                    let Ok(id) = n.Id() else { continue };
                    ids.insert(id);
                    if seen.as_ref().is_some_and(|s| !s.contains(&id)) {
                        newest = details(&n).ok().or(newest);
                    }
                }
                seen = Some(ids);
                if let Some(toast) = newest {
                    if let Ok(mut t) = LATEST.lock() {
                        *t = Some(toast);
                    }
                    unsafe { PostMessageW(hwnd as _, MESSAGE, 0, 0) };
                }
            }
            thread::sleep(Duration::from_secs(3));
        }
    });
}
