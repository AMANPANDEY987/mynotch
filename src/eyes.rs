//! Eyes that follow the pointer, blink, sleep and wake.
use std::cell::Cell;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    System::SystemInformation::GetTickCount64,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub const TIMER: usize = 5;
pub const HAPPY: u8 = 1;
pub const WORRIED: u8 = 2;

#[derive(Clone, Copy)]
struct Eyes {
    last: (i32, i32),
    moved: u64,
    x: f32,
    y: f32,
    smile: f32,
    open: f32,
    wide: f32,
    visible: bool,
    asleep: bool,
    fast: bool,
    mood: u8,
    mood_until: u64,
    woke: u64,
}

thread_local! {
    static EYES: Cell<Eyes> = const { Cell::new(Eyes {
        last: (0, 0), moved: 0, x: 0.0, y: 0.0, smile: 0.0, open: 1.0, wide: 0.0,
        visible: false, asleep: false, fast: false, mood: 0, mood_until: 0, woke: 0,
    }) };
}

fn get() -> Eyes { EYES.with(|c| c.get()) }
fn set(e: Eyes) { EYES.with(|c| c.set(e)); }
pub fn visible() -> bool { get().visible }
pub fn is_asleep() -> bool { get().asleep }

unsafe fn speed_up(hwnd: HWND, e: &mut Eyes) {
    e.fast = true;
    e.visible = true;
    SetTimer(hwnd, TIMER, 15, None);
}

pub unsafe fn start(hwnd: HWND) {
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    let mut e = get();
    e.last = (p.x, p.y);
    e.moved = GetTickCount64();
    speed_up(hwnd, &mut e);
    set(e);
}

/// Returns true if the eyes were asleep and have now woken up.
pub unsafe fn wake(hwnd: HWND) -> bool {
    let mut e = get();
    if !e.asleep { return false; }
    let now = GetTickCount64();
    e.asleep = false;
    e.moved = now;
    e.woke = now;
    speed_up(hwnd, &mut e);
    set(e);
    InvalidateRect(hwnd, std::ptr::null(), 0);
    true
}

pub unsafe fn react(hwnd: HWND, mood: u8) {
    let mut e = get();
    let now = GetTickCount64();
    e.asleep = false;
    e.moved = now;
    e.mood = mood;
    e.mood_until = now + 3000;
    speed_up(hwnd, &mut e);
    set(e);
}

pub unsafe fn tick(hwnd: HWND, sleep_ms: u64) {
    let old = get();
    let mut e = old;
    let now = GetTickCount64();
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    if (p.x - e.last.0).abs() + (p.y - e.last.1).abs() > 2 {
        e.last = (p.x, p.y);
        if !e.asleep { e.moved = now; }
    }
    let mut client: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut client);
    let small = client.bottom < 40 * GetDpiForWindow(hwnd) as i32 / 96;
    let idle = now.saturating_sub(e.moved);
    let mood = now < e.mood_until;
    if !mood { e.mood = 0; }
    if !e.asleep && sleep_ms > 0 && small && !mood && idle >= sleep_ms {
        e.asleep = true;
    }
    e.visible = e.asleep || mood || idle < 3800;

    let (mut tx, mut ty, mut smile, mut open) = (0.0, 0.0, 0.0, 1.0);
    if e.asleep {
        open = 0.0;
    } else if mood {
        if e.mood == HAPPY { smile = 1.0; }
    } else if idle < 2000 {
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
    if !e.asleep && smile == 0.0 && now % 4000 < 140 { open = 0.1; }
    let wide = if !e.asleep && now.saturating_sub(e.woke) < 700 { 1.0 } else { 0.0 };

    e.x += (tx - e.x) * 0.22;
    e.y += (ty - e.y) * 0.22;
    e.smile += (smile - e.smile) * 0.15;
    e.open += (open - e.open) * if e.asleep { 0.06 } else { 0.4 };
    e.wide += (wide - e.wide) * 0.25;

    let fast = e.visible && (!e.asleep || e.open > 0.02);
    if fast != e.fast {
        e.fast = fast;
        SetTimer(hwnd, TIMER, if fast { 15 } else { 100 }, None);
    }
    set(e);

    let changed = e.visible != old.visible
        || e.asleep != old.asleep
        || (e.visible
            && ((e.x - old.x).abs() > 0.004
                || (e.y - old.y).abs() > 0.004
                || (e.smile - old.smile).abs() > 0.004
                || (e.open - old.open).abs() > 0.004
                || (e.wide - old.wide).abs() > 0.004));
    if changed && small {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

pub unsafe fn draw(hwnd: HWND, dc: HDC) {
    let e = get();
    let k = GetDpiForWindow(hwnd) as f32 / 96.0;
    let (w, h) = ((64.0 * k) as i32, (26.0 * k) as i32);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let cover = |d: f32| (0.5 - d * k).clamp(0.0, 1.0);
    let circle = |x: f32, y: f32, r: f32| cover((x * x + y * y).sqrt() - r);
    let grow = 1.0 + 0.12 * e.wide;
    let (rx, ry) = (8.5 * grow, (10.0 * e.open * grow).max(1.2));
    let pupil = if e.mood == WORRIED { 2.8 } else { 4.6 };

    for row in 0..h {
        for col in 0..w {
            let x = (col as f32 + 0.5 - w as f32 / 2.0) / k;
            let y = (row as f32 + 0.5 - h as f32 / 2.0) / k;
            let ex = if x < 0.0 { x + 14.0 } else { x - 14.0 };

            let oval = ((ex / rx).powi(2) + (y / ry).powi(2)).sqrt();
            let eye = cover((oval - 1.0) * rx.min(ry));
            let mut v = eye * 245.0;
            if e.open > 0.35 {
                let (px, py) = (ex - e.x * 3.5, y - e.y * 4.5);
                v *= 1.0 - circle(px, py, pupil);
                v += (245.0 - v) * circle(px - 1.5, py + 1.5, 1.4) * eye;
            }
            v *= 1.0 - circle(ex, y - (23.0 - 13.0 * e.smile), 12.0);
            if e.mood == WORRIED {
                let inner = if x < 0.0 { ex } else { -ex };
                v *= 1.0 - cover(y - (-5.0 - inner * 0.5));
            }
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
