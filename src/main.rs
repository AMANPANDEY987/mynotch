

#![windows_subsystem = "windows"]

mod extras;
mod media;
mod notify;

use media::{Cmd, Track};
use std::{
    cell::{Cell, RefCell}, fs, path::PathBuf, ptr::{null, null_mut},
    sync::{mpsc::Sender, OnceLock},
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS},
    Graphics::Gdi::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::{GetLocalTime, GetTickCount64},
        Threading::CreateMutexW,
    },
    UI::{
        HiDpi::*,
        Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const APP: &str = "MyNotch"; // change to your app name
const WM_TRAY: u32 = WM_APP + 1;
const WM_MEDIA: u32 = WM_APP + 2;
const MOUSE_LEAVE: u32 = 0x02A3; // WM_MOUSELEAVE
const ANIM_TIMER: usize = 1;
const CLOCK_TIMER: usize = 2;
const STATS_TIMER: usize = 3;
const ANIM_MS: f32 = 150.0;
// Previous, play/pause, next: left, top, right, bottom (at 100% scaling)
const BUTTONS: [[f32; 4]; 3] = [
    [114.0, 94.0, 158.0, 128.0],
    [166.0, 94.0, 210.0, 128.0],
    [218.0, 94.0, 262.0, 128.0],
];

const fn rgb(r: u32, g: u32, b: u32) -> u32 { r | (g << 8) | (b << 16) }
const WHITE: u32 = rgb(255, 255, 255);
const GREY: u32 = rgb(160, 160, 160);
const ACCENTS: [(&str, u32); 4] = [
    ("Blue", rgb(76, 194, 255)),
    ("Green", rgb(80, 220, 130)),
    ("Orange", rgb(255, 160, 60)),
    ("Purple", rgb(180, 130, 255)),
];

#[derive(Clone, Copy)]
struct State {
    hover: bool,
    animate: bool,
    accent: usize,
    expanded: bool,
    tracking: bool,
    progress: f32, // 0 = collapsed, 1 = expanded
    from: f32,
    start: u64,
    taskbar_msg: u32,
}

thread_local! {
    static STATE: Cell<State> = const { Cell::new(State {
        hover: true, animate: true, accent: 0, expanded: false, tracking: false,
        progress: 0.0, from: 0.0, start: 0, taskbar_msg: 0,
    }) };
    static TRACK: RefCell<Option<Track>> = const { RefCell::new(None) };
}
static MEDIA: OnceLock<Sender<Cmd>> = OnceLock::new();

fn state() -> State { STATE.with(|c| c.get()) }
fn update(f: impl FnOnce(&mut State)) {
    STATE.with(|c| { let mut s = c.get(); f(&mut s); c.set(s); });
}
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

fn settings_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(APP).join("settings.ini"))
}

fn load_settings() {
    let Some(text) = settings_path().and_then(|p| fs::read_to_string(p).ok()) else { return };
    for line in text.lines() {
        match line.split_once('=') {
            Some(("hover", v)) => update(|s| s.hover = v == "1"),
            Some(("animate", v)) => update(|s| s.animate = v == "1"),
            Some(("accent", v)) => update(|s| {
                s.accent = v.parse::<usize>().unwrap_or(0).min(ACCENTS.len() - 1)
            }),
            _ => {}
        }
    }
}

fn save_settings() {
    let Some(path) = settings_path() else { return };
    let s = state();
    if let Some(dir) = path.parent() { let _ = fs::create_dir_all(dir); }
    let _ = fs::write(path, format!(
        "hover={}\nanimate={}\naccent={}\n", s.hover as u8, s.animate as u8, s.accent));
}

/// Adds, updates or removes the tray icon. The icon is drawn in code.
unsafe fn tray(hwnd: HWND, action: u32) {
    let color = ACCENTS[state().accent].1;
    let mut pixels = [0u8; 32 * 32 * 4];
    for y in 8..22i32 {
        for x in 2..30i32 {
            let dx = (8 - x).max(x - 23).max(0);
            let dy = (y - 15).max(0);
            if dx * dx + dy * dy <= 36 {
                let i = ((y * 32 + x) * 4) as usize;
                pixels[i..i + 4].copy_from_slice(&[
                    (color >> 16) as u8, (color >> 8) as u8, color as u8, 255]);
            }
        }
    }
    let mask = [0u8; 128];
    let icon = CreateIcon(GetModuleHandleW(null()), 32, 32, 1, 32, mask.as_ptr(), pixels.as_ptr());

    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon;
    for (dst, src) in data.szTip.iter_mut().zip(wide(APP)) { *dst = src; }
    Shell_NotifyIconW(action, &data);
    DestroyIcon(icon);
}

unsafe fn scale(hwnd: HWND, value: f32) -> i32 {
    (value * GetDpiForWindow(hwnd) as f32 / 96.0).round() as i32
}

unsafe fn area(hwnd: HWND, l: f32, t: f32, r: f32, b: f32) -> RECT {
    RECT { left: scale(hwnd, l), top: scale(hwnd, t), right: scale(hwnd, r), bottom: scale(hwnd, b) }
}

/// Sizes and centres the notch at the top of the primary screen.
unsafe fn layout(hwnd: HWND) {
    let p = state().progress;
    let w = scale(hwnd, 170.0 + 250.0 * p);
    let h = scale(hwnd, 26.0 + 142.0 * p);
    let r = scale(hwnd, 13.0);
    let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    SetWindowPos(hwnd, HWND_TOPMOST, x, 0, w, h, SWP_NOACTIVATE);
    let region = CreateRoundRectRgn(0, -r * 2, w + 1, h + 1, r * 2, r * 2);
    SetWindowRgn(hwnd, region, 1);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn set_expanded(hwnd: HWND, expanded: bool) {
    if state().expanded == expanded { return; }
    update(|s| {
        s.expanded = expanded;
        s.from = s.progress;
        s.start = GetTickCount64();
    });
    // Stats are only measured while the notch is open.
    if expanded {
        extras::start();
        SetTimer(hwnd, STATS_TIMER, 1000, None);
    } else {
        KillTimer(hwnd, STATS_TIMER);
    }
    if state().animate {
        SetTimer(hwnd, ANIM_TIMER, 15, None);
    } else {
        KillTimer(hwnd, ANIM_TIMER);
        update(|s| s.progress = if expanded { 1.0 } else { 0.0 });
        layout(hwnd);
    }
}

unsafe fn animate(hwnd: HWND) {
    let s = state();
    let t = ((GetTickCount64() - s.start) as f32 / ANIM_MS).min(1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    let target = if s.expanded { 1.0 } else { 0.0 };
    update(|s| s.progress = s.from + (target - s.from) * ease);
    if t >= 1.0 { KillTimer(hwnd, ANIM_TIMER); }
    layout(hwnd);
}

/// Redraws the clock and sleeps until the next minute begins.
unsafe fn tick(hwnd: HWND) {
    let mut now: SYSTEMTIME = std::mem::zeroed();
    GetLocalTime(&mut now);
    let wait = 60_000 - (now.wSecond as u32 * 1000 + now.wMilliseconds as u32).min(59_999);
    SetTimer(hwnd, CLOCK_TIMER, wait + 50, None);
    InvalidateRect(hwnd, null(), 0);
}

fn clock_text() -> String {
    let mut buf = [0u16; 64];
    let n = unsafe {
        GetTimeFormatEx(null(), TIME_NOSECONDS, null(), null(), buf.as_mut_ptr(), 64)
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

fn date_text() -> String {
    let mut buf = [0u16; 64];
    let format = wide("dddd, d MMMM");
    let n = unsafe {
        GetDateFormatEx(null(), 0, null(), format.as_ptr(), buf.as_mut_ptr(), 64, null())
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

unsafe fn text(hwnd: HWND, dc: HDC, value: &str, mut rect: RECT, size: f32, color: u32, align: u32) {
    let font = CreateFontW(
        -scale(hwnd, size), 0, 0, 0, 400, 0, 0, 0,
        DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr());
    let old = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, wide(value).as_ptr(), -1, &mut rect,
        align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
    SelectObject(dc, old);
    DeleteObject(font);
}

unsafe fn picture(dc: HDC, pixels: &[u8], to: RECT) {
    let size = media::ART as i32;
    if pixels.len() != (size * size * 4) as usize { return; }
    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = size;
    info.bmiHeader.biHeight = -size; // top row first
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    SetStretchBltMode(dc, HALFTONE);
    SetBrushOrgEx(dc, 0, 0, null_mut());
    StretchDIBits(dc, to.left, to.top, to.right - to.left, to.bottom - to.top,
        0, 0, size, size, pixels.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
}

/// Fills a shape whose points are offsets from a centre point.
unsafe fn shape(hwnd: HWND, dc: HDC, centre: (f32, f32), points: &[(f32, f32)]) {
    let p: Vec<POINT> = points.iter()
        .map(|&(x, y)| POINT { x: scale(hwnd, centre.0 + x), y: scale(hwnd, centre.1 + y) })
        .collect();
    Polygon(dc, p.as_ptr(), p.len() as i32);
}

unsafe fn controls(hwnd: HWND, dc: HDC, playing: bool) {
    let brush = CreateSolidBrush(ACCENTS[state().accent].1);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let c = BUTTONS.map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0));

    shape(hwnd, dc, c[0], &[(-9.0, -8.0), (-5.0, -8.0), (-5.0, 8.0), (-9.0, 8.0)]);
    shape(hwnd, dc, c[0], &[(8.0, -8.0), (8.0, 8.0), (-4.0, 0.0)]);
    if playing {
        shape(hwnd, dc, c[1], &[(-7.0, -9.0), (-2.0, -9.0), (-2.0, 9.0), (-7.0, 9.0)]);
        shape(hwnd, dc, c[1], &[(3.0, -9.0), (8.0, -9.0), (8.0, 9.0), (3.0, 9.0)]);
    } else {
        shape(hwnd, dc, c[1], &[(-6.0, -10.0), (10.0, 0.0), (-6.0, 10.0)]);
    }
    shape(hwnd, dc, c[2], &[(-8.0, -8.0), (4.0, 0.0), (-8.0, 8.0)]);
    shape(hwnd, dc, c[2], &[(5.0, -8.0), (9.0, -8.0), (9.0, 8.0), (5.0, 8.0)]);

    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(brush);
}

unsafe fn draw(hwnd: HWND, dc: HDC, track: Option<&Track>) {
    let s = state();
    let accent = ACCENTS[s.accent].1;
    if s.progress <= 0.01 {
        text(hwnd, dc, &clock_text(), area(hwnd, 0.0, 0.0, 170.0, 26.0), 14.0, WHITE, DT_CENTER);
        if let Some(t) = track {
            if let Some(art) = &t.art { picture(dc, art, area(hwnd, 12.0, 3.0, 32.0, 23.0)); }
            if t.playing {
                text(hwnd, dc, "●", area(hwnd, 138.0, 0.0, 158.0, 24.0), 11.0, accent, DT_CENTER);
            }
        }
    } else if s.progress >= 0.99 {
        text(hwnd, dc, &clock_text(), area(hwnd, 20.0, 6.0, 140.0, 32.0), 18.0, WHITE, DT_LEFT);
        text(hwnd, dc, &date_text(), area(hwnd, 140.0, 6.0, 400.0, 32.0), 13.0, GREY, DT_RIGHT);
        text(hwnd, dc, &extras::line(), area(hwnd, 20.0, 136.0, 400.0, 160.0), 12.0, GREY, DT_CENTER);
                if let Some(n) = notify::current() {
            text(hwnd, dc, &n.app, area(hwnd, 20.0, 44.0, 400.0, 64.0), 12.0, accent, DT_LEFT);
            text(hwnd, dc, &n.title, area(hwnd, 20.0, 68.0, 400.0, 92.0), 16.0, WHITE, DT_LEFT);
            text(hwnd, dc, &n.body, area(hwnd, 20.0, 94.0, 400.0, 118.0), 13.0, GREY, DT_LEFT);
            return;
        }
        let Some(t) = track else {
            text(hwnd, dc, "Nothing playing", area(hwnd, 0.0, 40.0, 420.0, 128.0), 14.0, GREY, DT_CENTER);
            return;
        };
        let art_area = area(hwnd, 20.0, 46.0, 100.0, 126.0);
        match &t.art {
            Some(art) => picture(dc, art, art_area),
            None => text(hwnd, dc, "♪", art_area, 36.0, accent, DT_CENTER),
        }
        text(hwnd, dc, &t.title, area(hwnd, 114.0, 44.0, 400.0, 68.0), 16.0, WHITE, DT_LEFT);
        text(hwnd, dc, &t.artist, area(hwnd, 114.0, 68.0, 400.0, 90.0), 13.0, GREY, DT_LEFT);
        controls(hwnd, dc, t.playing);
    }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);

    let dc = CreateCompatibleDC(screen);
    let bitmap = CreateCompatibleBitmap(screen, rc.right, rc.bottom);
    let old_bitmap = SelectObject(dc, bitmap);
    FillRect(dc, &rc, GetStockObject(BLACK_BRUSH));
    SetBkMode(dc, TRANSPARENT as i32);

    TRACK.with(|t| draw(hwnd, dc, t.borrow().as_ref()));

    BitBlt(screen, 0, 0, rc.right, rc.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_bitmap);
    DeleteObject(bitmap);
    DeleteDC(dc);
    EndPaint(hwnd, &ps);
}

/// Returns true if the click was on a media button.
unsafe fn click_button(hwnd: HWND, x: i32, y: i32) -> bool {
      if state().progress < 0.99 || notify::current().is_some() || TRACK.with(|t| t.borrow().is_none()) { return false; }
    for (i, b) in BUTTONS.iter().enumerate() {
        let r = area(hwnd, b[0], b[1], b[2], b[3]);
        if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            let cmd = match i { 0 => Cmd::Previous, 1 => Cmd::PlayPause, _ => Cmd::Next };
            if let Some(sender) = MEDIA.get() { let _ = sender.send(cmd); }
            return true;
        }
    }
    false
}

unsafe fn menu(hwnd: HWND) {
    let s = state();
    let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
    let root = CreatePopupMenu();
    let colors = CreatePopupMenu();
    for (i, (name, _)) in ACCENTS.iter().enumerate() {
        AppendMenuW(colors, check(s.accent == i), 10 + i, wide(name).as_ptr());
    }
    AppendMenuW(root, check(s.hover), 1, wide("Expand on hover").as_ptr());
    AppendMenuW(root, check(s.animate), 2, wide("Animations").as_ptr());
    AppendMenuW(root, MF_POPUP, colors as usize, wide("Accent colour").as_ptr());
    AppendMenuW(root, MF_STRING, 4, wide("Test notification access").as_ptr());
    AppendMenuW(root, MF_SEPARATOR, 0, null());
    AppendMenuW(root, MF_STRING, 3, wide("Exit").as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let choice = TrackPopupMenu(root, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        pt.x, pt.y, 0, hwnd, null()) as usize;
    DestroyMenu(root);

    match choice {
        1 => update(|s| s.hover = !s.hover),
        2 => update(|s| s.animate = !s.animate),
        3 => { DestroyWindow(hwnd); return; }
        4 => { extras::test_notifications(); return; }
        10..=13 => {
            update(|s| s.accent = choice - 10);
            tray(hwnd, NIM_MODIFY);
            InvalidateRect(hwnd, null(), 0);
        }
        _ => return,
    }
    save_settings();
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_TIMER if wp == ANIM_TIMER => animate(hwnd),
        WM_TIMER if wp == CLOCK_TIMER => tick(hwnd),
        WM_TIMER if wp == STATS_TIMER => {
            extras::refresh();
            InvalidateRect(hwnd, null(), 0);
        }
        // Clock changed or PC woke up
        WM_TIMECHANGE => tick(hwnd),
        WM_POWERBROADCAST => { tick(hwnd); return 1; }
                notify::MESSAGE => {
            set_expanded(hwnd, true);
            SetTimer(hwnd, 4, 5000, None);
            InvalidateRect(hwnd, null(), 0);
        }
        WM_TIMER if wp == 4 => {
            KillTimer(hwnd, 4);
            notify::clear();
            if !state().tracking { set_expanded(hwnd, false); }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_MEDIA => {
            let new = *Box::from_raw(lp as *mut Option<Track>);
            let changed = TRACK.with(|t| {
                let changed = *t.borrow() != new;
                if changed { *t.borrow_mut() = new; }
                changed
            });
            if changed { InvalidateRect(hwnd, null(), 0); }
        }
        WM_MOUSEMOVE => {
            if !state().tracking {
                let mut event = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut event);
                update(|s| s.tracking = true);
                if state().hover { set_expanded(hwnd, true); }
            }
        }
        MOUSE_LEAVE => {
            update(|s| s.tracking = false);
            set_expanded(hwnd, false);
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            if !click_button(hwnd, x, y) {
                let s = state();
                set_expanded(hwnd, s.hover || !s.expanded);
            }
        }
        WM_RBUTTONUP => menu(hwnd),
        WM_TRAY => {
            if lp as u32 == WM_LBUTTONUP || lp as u32 == WM_RBUTTONUP { menu(hwnd); }
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => layout(hwnd),
        WM_DESTROY => {
            tray(hwnd, NIM_DELETE);
            PostQuitMessage(0);
        }
        m if m != 0 && m == state().taskbar_msg => tray(hwnd, NIM_ADD),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

fn main() {
    unsafe {
        CreateMutexW(null(), 0, wide("Local\\MyNotchSingleInstance").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS { return; }

        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        load_settings();

        let class_name = wide("MyNotchWindow");
        let instance = GetModuleHandleW(null());
        let mut class: WNDCLASSW = std::mem::zeroed();
        class.lpfnWndProc = Some(wndproc);
        class.hInstance = instance;
        class.lpszClassName = class_name.as_ptr();
        class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        RegisterClassW(&class);

        let message = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        update(|s| s.taskbar_msg = message);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(), wide(APP).as_ptr(), WS_POPUP,
            0, 0, 0, 0, null_mut(), null_mut(), instance, null());
        if hwnd.is_null() { return; }

        layout(hwnd);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        tray(hwnd, NIM_ADD);
        tick(hwnd);
                notify::start(hwnd as isize);

        let target = hwnd as isize;
        let _ = MEDIA.set(media::start(move |track| {
            let data = Box::into_raw(Box::new(track));
            if PostMessageW(target as HWND, WM_MEDIA, 0, data as LPARAM) == 0 {
                drop(Box::from_raw(data));
            }
        }));

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
