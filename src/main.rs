#![windows_subsystem = "windows"]

use std::{cell::Cell, fs, path::PathBuf, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64, Threading::CreateMutexW},
    UI::{
        HiDpi::*,
        Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const APP: &str = "MyNotch"; // change to your app name
const WM_TRAY: u32 = WM_APP + 1;
const MOUSE_LEAVE: u32 = 0x02A3; // WM_MOUSELEAVE
const ANIM_TIMER: usize = 1;
const ANIM_MS: f32 = 150.0;

const fn rgb(r: u32, g: u32, b: u32) -> u32 { r | (g << 8) | (b << 16) }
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
}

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
            // round the two bottom corners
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

/// Sizes and centres the notch at the top of the primary screen.
unsafe fn layout(hwnd: HWND) {
    let p = state().progress;
    let w = scale(hwnd, 180.0 + 240.0 * p);
    let h = scale(hwnd, 28.0 + 92.0 * p);
    let r = scale(hwnd, 14.0);
    let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    SetWindowPos(hwnd, HWND_TOPMOST, x, 0, w, h, SWP_NOACTIVATE);
    // Starting the region above the window leaves the top corners square.
    let region = CreateRoundRectRgn(0, -r * 2, w + 1, h + 1, r * 2, r * 2);
    SetWindowRgn(hwnd, region, 1); // Windows now owns the region
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn set_expanded(hwnd: HWND, expanded: bool) {
    if state().expanded == expanded { return; }
    update(|s| {
        s.expanded = expanded;
        s.from = s.progress;
        s.start = GetTickCount64();
    });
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

unsafe fn text(hwnd: HWND, dc: HDC, value: &str, mut area: RECT, size: f32, color: u32) {
    let font = CreateFontW(
        -scale(hwnd, size), 0, 0, 0, 400, 0, 0, 0,
        DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr());
    let old = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, wide(value).as_ptr(), -1, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    SelectObject(dc, old);
    DeleteObject(font);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);

    // Draw off screen first to avoid flicker.
    let dc = CreateCompatibleDC(screen);
    let bitmap = CreateCompatibleBitmap(screen, rc.right, rc.bottom);
    let old_bitmap = SelectObject(dc, bitmap);
    FillRect(dc, &rc, GetStockObject(BLACK_BRUSH));
    SetBkMode(dc, TRANSPARENT as i32);

    let s = state();
    let accent = ACCENTS[s.accent].1;
    if s.progress >= 0.99 {
        let mid = rc.bottom / 2;
        text(hwnd, dc, APP, RECT { bottom: mid, ..rc }, 22.0, rgb(255, 255, 255));
        text(hwnd, dc, "Stage 1 is running", RECT { top: mid, ..rc }, 14.0, accent);
    } else if s.progress <= 0.01 {
        let d = scale(hwnd, 8.0);
        let (x, y) = ((rc.right - d) / 2, (rc.bottom - d) / 2);
        let brush = CreateSolidBrush(accent);
        let old_brush = SelectObject(dc, brush);
        let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
        Ellipse(dc, x, y, x + d, y + d);
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(brush);
    }

    BitBlt(screen, 0, 0, rc.right, rc.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_bitmap);
    DeleteObject(bitmap);
    DeleteDC(dc);
    EndPaint(hwnd, &ps);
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
    AppendMenuW(root, MF_SEPARATOR, 0, null());
    AppendMenuW(root, MF_STRING, 3, wide("Exit").as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd); // lets the menu close when you click elsewhere
    let choice = TrackPopupMenu(root, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        pt.x, pt.y, 0, hwnd, null()) as usize;
    DestroyMenu(root); // also destroys the submenu

    match choice {
        1 => update(|s| s.hover = !s.hover),
        2 => update(|s| s.animate = !s.animate),
        3 => { DestroyWindow(hwnd); return; }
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
            let s = state();
            set_expanded(hwnd, s.hover || !s.expanded);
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
        // Explorer restarted, so the tray icon must be added again.
        m if m != 0 && m == state().taskbar_msg => tray(hwnd, NIM_ADD),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

fn main() {
    unsafe {
        // Allow only one copy to run.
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

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
