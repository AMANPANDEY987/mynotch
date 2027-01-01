src/extras.rs (new file)
Rust

//! System stats and the notification access test.
use std::cell::{Cell, RefCell};
use windows::{
    Foundation::TypedEventHandler,
    UI::Notifications::{Management::*, NotificationKinds},
};
use windows_sys::Win32::{
    Foundation::FILETIME,
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::GetSystemTimes,
    },
    UI::WindowsAndMessaging::{MessageBoxW, MB_OK, MB_SETFOREGROUND, MB_TOPMOST},
};

thread_local! {
    static LAST: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    static LINE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Returns (idle, total) processor time since Windows started.
fn cpu_times() -> (u64, u64) {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    let n = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    (n(idle), n(kernel) + n(user)) // kernel time includes idle time
}

fn build(cpu: Option<u64>) -> String {
    let cpu = cpu.map_or("--".to_string(), |v| v.to_string());
    let mut memory: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    unsafe { GlobalMemoryStatusEx(&mut memory) };

    let mut free = 0u64;
    let drive = crate::wide("C:\\");
    unsafe {
        GetDiskFreeSpaceExW(drive.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    format!("CPU {cpu}%     RAM {}%     C: {} GB free", memory.dwMemoryLoad, free >> 30)
}

/// Call when the notch opens.
pub fn start() {
    LAST.with(|l| l.set(cpu_times()));
    LINE.with(|l| *l.borrow_mut() = build(None));
}

/// Call on each timer tick while the notch is open.
pub fn refresh() {
    let now = cpu_times();
    let before = LAST.with(|l| l.replace(now));
    let total = now.1.saturating_sub(before.1);
    let idle = now.0.saturating_sub(before.0);
    let cpu = (total > 0).then(|| total.saturating_sub(idle) * 100 / total);
    LINE.with(|l| *l.borrow_mut() = build(cpu));
}

pub fn line() -> String {
    LINE.with(|l| l.borrow().clone())
}

fn probe() -> String {
    let listener = match UserNotificationListener::Current() {
        Ok(l) => l,
        Err(e) => return format!("Listener failed: {e}"),
    };

    let access = match listener.RequestAccessAsync().and_then(|a| a.get()) {
        Ok(UserNotificationListenerAccessStatus::Allowed) => "Allowed".to_string(),
        Ok(UserNotificationListenerAccessStatus::Denied) => "Denied".to_string(),
        Ok(_) => "Unspecified".to_string(),
        Err(e) => format!("Failed: {e}"),
    };

    let read = match listener
        .GetNotificationsAsync(NotificationKinds::Toast)
        .and_then(|a| a.get())
        .and_then(|list| list.Size())
    {
        Ok(count) => format!("OK, {count} found"),
        Err(e) => format!("Failed: {e}"),
    };

    let handler = TypedEventHandler::new(|_, _| Ok(()));
    let events = match listener.NotificationChanged(&handler) {
        Ok(token) => {
            let _ = listener.RemoveNotificationChanged(token);
            "OK".to_string()
        }
        Err(e) => format!("Failed: {e}"),
    };

    format!("Access: {access}\nRead: {read}\nEvents: {events}")
}

/// Runs in the background so the notch does not freeze.
pub fn test_notifications() {
    std::thread::spawn(|| {
        let message = crate::wide(&probe());
        let title = crate::wide("Notification test");
        unsafe {
            MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(),
                MB_OK | MB_SETFOREGROUND | MB_TOPMOST)
        };
    });
}
