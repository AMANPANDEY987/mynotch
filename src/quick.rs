//! Quick buttons: Wi-Fi, Bluetooth, volume and notification sound.
use std::{fs, os::windows::process::CommandExt, path::PathBuf, process::Command, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{InvalidateRect, DT_CENTER, HDC},
    UI::{Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub const FIRST: usize = 20;

pub fn rect(i: usize, y: f32) -> [f32; 4] {
    let x = 12.0 + i as f32 * 100.0;
    [x, y, x + 96.0, y + 26.0]
}

fn marker() -> Option<PathBuf> {
    Some(crate::settings_path()?.with_file_name("silent"))
}

pub unsafe fn draw(hwnd: HWND, dc: HDC, y: f32, hot: usize) {
    let silent = marker().map_or(false, |m| m.exists());
    let names = ["Wi-Fi", "Bluetooth", "Volume", if silent { "Sound off" } else { "Sound on" }];
    for (i, name) in names.iter().enumerate() {
        let r = rect(i, y);
        let back = if hot == FIRST + i { crate::HOVER } else { crate::CARD };
        let a = crate::area(hwnd, r[0], r[1], r[2], r[3]);
        crate::rounded(hwnd, dc, a, 9.0, back);
        let color = if i == 3 && silent { crate::GREY } else { crate::WHITE };
        crate::text(hwnd, dc, name, a, 12.0, color, DT_CENTER);
    }
}

unsafe fn open(target: &str) {
    ShellExecuteW(null_mut(), crate::wide("open").as_ptr(), crate::wide(target).as_ptr(),
        null(), null(), SW_SHOWNORMAL);
}

unsafe fn key(code: u16) {
    keybd_event(code as u8, 0, 0, 0);
    keybd_event(code as u8, 0, KEYEVENTF_KEYUP, 0);
}

fn toggle_sound() {
    let Some(file) = marker() else { return };
    let silent = !file.exists();
    if silent {
        if let Some(dir) = file.parent() { let _ = fs::create_dir_all(dir); }
        let _ = fs::write(&file, "1");
    } else {
        let _ = fs::remove_file(&file);
    }
    let _ = Command::new("reg")
        .args(["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings",
            "/v", "NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND", "/t", "REG_DWORD",
            "/d", if silent { "0" } else { "1" }, "/f"])
        .creation_flags(0x08000000)
        .spawn();
}

pub unsafe fn press(hwnd: HWND, i: usize) {
    match i {
        0 => open("ms-availablenetworks:"),
        1 => open("ms-settings:bluetooth"),
        2 => key(VK_VOLUME_MUTE),
        _ => toggle_sound(),
    }
    InvalidateRect(hwnd, null(), 0);
}

/// Mouse wheel over the Volume button.
pub unsafe fn wheel(hot: usize, up: bool) {
    if hot == FIRST + 2 { key(if up { VK_VOLUME_UP } else { VK_VOLUME_DOWN }); }
}
