//! Two smooth eyes that follow the mouse pointer.
use std::cell::Cell;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    System::SystemInformation::GetTickCount64,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub const TIMER: usize = 5;
const LOOK_FRONT_MS: u64 = 2000; // pointer rest time before smiling
const SMILE_MS: u64 = 1800; // how long the smile stays

#[derive(Clone, Copy)]
struct Eyes {
    last: (i32, i32),
    moved: u64,
    x: f32,
    y: f32,
    smile: f32,
    visible: bool,
}

thread_local! {
    static EYES: Cell<Eyes> = const { Cell::new(Eyes {
        last: (0, 0), moved: 0, x: 0.0, y: 0.0, smile: 0.0, visible: false,
    }) };
}

pub unsafe fn start(hwnd: HWND) {
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    EYES.with(|c| {
        let mut e = c.get();
        e.last = (p.x, p.y);
        c.set(e);
    });
    SetTimer(hwnd, TIMER, 100, None);
}

pub fn visible() -> bool {
    EYES.with(|c| c.get().visible)
}

pub unsafe fn tick(hwnd: HWND) {
    let old = EYES.with(|c| c.get());
    let mut e = old;
    let now = GetTickCount64();
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    if (p.x - e.last.0).abs() + (p.y - e.last.1).abs() > 2 {
        e.last = (p.x, p.y);
        e.moved = now;
    }
    let idle = now.saturating_sub(e.moved);
    e.visible = e.moved > 0 && idle < LOOK_FRONT_MS + SMILE_MS;

    let (mut tx, mut ty, mut smile) = (0.0, 0.0, 0.0);
    if idle < LOOK_FRONT_MS {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut r);
        let dx = (p.x - (r.left + r.right) / 2) as f32;
        let dy = (p.y - (r.top + r.bottom) / 2) as f32;
        let len = (dx * dx + dy * dy).sqrt() + 120.0;
        tx = dx / len;
        ty = dy / len;
    } else {
        smile = 1.0;
    }
    e.x += (tx - e.x) * 0.22;
    e.y += (ty - e.y) * 0.22;
    e.smile += (smile - e.smile) * 0.15;
    EYES.with(|c| c.set(e));

    if e.visible != old.visible {
        SetTimer(hwnd, TIMER, if e.visible { 15 } else { 100 }, None);
    }
    let changed = e.visible != old.visible
        || (e.visible
            && ((e.x - old.x).abs() > 0.004
                || (e.y - old.y).abs() > 0.004
                || (e.smile - old.smile).abs() > 0.004));
    let mut client: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut client);
    let small = client.bottom < 40 * GetDpiForWindow(hwnd) as i32 / 96;
    if changed && small {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

/// Draws the eyes pixel by pixel so the edges stay smooth.
pub unsafe fn draw(hwnd: HWND, dc: HDC) {
    let e = EYES.with(|c| c.get());
    let k = GetDpiForWindow(hwnd) as f32 / 96.0;
    let (w, h) = ((80.0 * k) as i32, (26.0 * k) as i32);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let cover = |d: f32| (0.5 - d * k).clamp(0.0, 1.0);
    let circle = |x: f32, y: f32, r: f32| cover((x * x + y * y).sqrt() - r);

    for row in 0..h {
        for col in 0..w {
            let x = (col as f32 + 0.5 - w as f32 / 2.0) / k;
            let y = (row as f32 + 0.5 - h as f32 / 2.0) / k;
            let ex = if x < 0.0 { x + 14.0 } else { x - 14.0 };

            let oval = ((ex / 8.5).powi(2) + (y / 10.0).powi(2)).sqrt();
            let eye = cover((oval - 1.0) * 8.5);
            let (px, py) = (ex - e.x * 3.5, y - e.y * 4.5);
            let mut v = eye * 245.0 * (1.0 - circle(px, py, 4.6));
            v += (245.0 - v) * circle(px - 1.6, py + 1.6, 1.4) * eye;
            // lower lid rises to make happy eyes
            v *= 1.0 - circle(ex, y - (23.0 - 13.0 * e.smile), 12.0);

            if y > 3.0 {
                let arc = ((x * x + (y - 2.0).powi(2)).sqrt() - 4.0).abs() - 0.8;
                v = v.max(cover(arc) * e.smile * 245.0);
            }
            let i = ((row * w + col) * 4) as usize;
            pixels[i..i + 4].copy_from_slice(&[v as u8, v as u8, v as u8, 255]);
        }
    }

    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let left = (85.0 * k) as i32 - w / 2;
    let top = (14.0 * k) as i32 - h / 2;
    StretchDIBits(dc, left, top, w, h, 0, 0, w, h,
        pixels.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
}
