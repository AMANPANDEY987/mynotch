#![windows_subsystem = "windows"]

mod extras;
mod eyes;
mod media;
mod notify;
mod quick;
mod tools;

use media::{Cmd, Track};
use std::{
    cell::{Cell, RefCell}, fs, path::PathBuf, ptr::{null, null_mut},
    sync::{mpsc::Sender, Once, OnceLock},
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS},
    Graphics::Gdi::*,
    System::{
        DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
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

const APP: &str = "MyNotch";
const WM_TRAY: u32 = WM_APP + 1;
const WM_MEDIA: u32 = WM_APP + 2;
const MOUSE_LEAVE: u32 = 0x02A3;
const ANIM_TIMER: usize = 1;
const CLOCK_TIMER: usize = 2;
const STATS_TIMER: usize = 3;
const BANNER_TIMER: usize = 4;
const STUDY_TIMER: usize = 6;
const RAM_TIMER: usize = 7;
const ANIM_MS: f32 = 180.0;
const NO_BUTTON: usize = 99;
const CLIP_BUTTON: usize = 10;
const BUTTONS: [[f32; 4]; 3] = [
    [112.0, 92.0, 144.0, 124.0],
    [156.0, 92.0, 188.0, 124.0],
    [200.0, 92.0, 232.0, 124.0],
];

const fn rgb(r: u32, g: u32, b: u32) -> u32 { r | (g << 8) | (b << 16) }
const BLACK: u32 = rgb(0, 0, 0);
const CARD: u32 = rgb(20, 20, 23);
const HOVER: u32 = rgb(50, 50, 56);
const WHITE: u32 = rgb(245, 245, 247);
const GREY: u32 = rgb(145, 145, 152);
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
    music: bool,
    stats: bool,
    notices: bool,
    hide: bool,
    seconds: u32,
    sleep: u32,
    ram_alert: bool,
    clips: bool,
    phase: u8, // 0 = off, 1 = study, 2 = break
    long: bool,
    ends: u64,
    last_ram: u64,
    mood: u8,
    hot: usize,
    expanded: bool,
    tracking: bool,
    progress: f32,
    from: f32,
    start: u64,
    taskbar_msg: u32,
}

thread_local! {
    static STATE: Cell<State> = const { Cell::new(State {
        hover: true, animate: true, accent: 0, music: true, stats: true, notices: true,
        hide: false, seconds: 5, sleep: 45, ram_alert: true, clips: true, phase: 0,
        long: false, ends: 0, last_ram: 0, mood: 0, hot: NO_BUTTON, expanded: false,
        tracking: false, progress: 0.0, from: 0.0, start: 0, taskbar_msg: 0,
    }) };
    static TRACK: RefCell<Option<Track>> = const { RefCell::new(None) };
    static CLIPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static ALERT: RefCell<Option<(String, String, String)>> = const { RefCell::new(None) };
}
static MEDIA: OnceLock<Sender<Cmd>> = OnceLock::new();
static NOTIFY: Once = Once::new();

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
        let Some((key, v)) = line.split_once('=') else { continue };
        let on = v == "1";
        let number = v.parse::<u32>().unwrap_or(0);
        update(|s| match key {
            "hover" => s.hover = on,
            "animate" => s.animate = on,
            "music" => s.music = on,
            "stats" => s.stats = on,
            "notices" => s.notices = on,
            "hide" => s.hide = on,
            "ramalert" => s.ram_alert = on,
            "clips" => s.clips = on,
            "sleep" => s.sleep = number.min(120),
            "seconds" => s.seconds = number.clamp(3, 8),
            "accent" => s.accent = (number as usize).min(ACCENTS.len() - 1),
            _ => {}
        });
    }
}

fn save_settings() {
    let Some(path) = settings_path() else { return };
    let s = state();
    if let Some(dir) = path.parent() { let _ = fs::create_dir_all(dir); }
    let _ = fs::write(path, format!(
        "hover={}\nanimate={}\naccent={}\nmusic={}\nstats={}\nnotices={}\nhide={}\nseconds={}\nsleep={}\nramalert={}\nclips={}\n",
        s.hover as u8, s.animate as u8, s.accent, s.music as u8, s.stats as u8,
        s.notices as u8, s.hide as u8, s.seconds, s.sleep, s.ram_alert as u8, s.clips as u8));
}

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

/// The card to show: our own alert first, then a Windows notification.
fn toast() -> Option<(String, String, String)> {
    if let Some(alert) = ALERT.with(|a| a.borrow().clone()) { return Some(alert); }
    let n = notify::current()?;
    if state().hide {
        Some((n.app, "New notification".to_string(), "Text hidden".to_string()))
    } else {
        Some((n.app, n.title, n.body))
    }
}

fn clip_count() -> usize {
    if state().clips { CLIPS.with(|c| c.borrow().len()) } else { 0 }
}

fn has_card() -> bool { state().music || toast().is_some() }

fn clip_top() -> f32 {
    let mut y = if has_card() { 138.0 } else { 44.0 };
    if state().stats { y += 36.0; }
    y
}

fn full_height() -> f32 {
        clip_top() + clip_count() as f32 * 26.0 + if clip_count() > 0 { 4.0 } else { 0.0 } + 34.0
}

unsafe fn layout(hwnd: HWND) {
    let p = state().progress;
    let w = scale(hwnd, 170.0 + 250.0 * p);
    let h = scale(hwnd, 28.0 + (full_height() - 28.0) * p);
    let r = scale(hwnd, 14.0 + 8.0 * p);
    let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    SetWindowPos(hwnd, HWND_TOPMOST, x, 0, w, h, SWP_NOACTIVATE);
    let region = CreateRoundRectRgn(0, -r * 2, w + 1, h + 1, r * 2, r * 2);
    SetWindowRgn(hwnd, region, 1);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn start_stats(hwnd: HWND) {
    extras::start();
    SetTimer(hwnd, STATS_TIMER, 1000, None);
}

unsafe fn start_media(hwnd: HWND) {
    if MEDIA.get().is_some() { return; }
    let target = hwnd as isize;
    let _ = MEDIA.set(media::start(move |track| {
        let data = Box::into_raw(Box::new(track));
        if PostMessageW(target as HWND, WM_MEDIA, 0, data as LPARAM) == 0 {
            drop(Box::from_raw(data));
        }
    }));
}

fn start_notices(hwnd: HWND) {
    NOTIFY.call_once(|| notify::start(hwnd as isize));
}

unsafe fn set_expanded(hwnd: HWND, expanded: bool) {
    if state().expanded == expanded { return; }
    update(|s| {
        s.expanded = expanded;
        s.from = s.progress;
        s.start = GetTickCount64();
    });
    if expanded && state().stats {
        start_stats(hwnd);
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

unsafe fn show_alert(hwnd: HWND, app: &str, title: &str, body: &str, mood: u8) {
    ALERT.with(|a| *a.borrow_mut() = Some((app.to_string(), title.to_string(), body.to_string())));
    update(|s| s.mood = mood);
    set_expanded(hwnd, true);
    SetTimer(hwnd, BANNER_TIMER, state().seconds * 1000, None);
    layout(hwnd);
}

unsafe fn check_ram(hwnd: HWND, force: bool) {
    let s = state();
    let now = GetTickCount64();
    let load = tools::ram_load();
    let due = s.ram_alert && load >= 90 && (s.last_ram == 0 || now - s.last_ram > 600_000);
    if !force && !due { return; }
    update(|s| s.last_ram = now);
    let body = match tools::biggest_app() {
        Some((name, mb)) => format!("Most used: {name}, about {mb} MB"),
        None => "Close apps you do not need".to_string(),
    };
    show_alert(hwnd, "RAM alert", &format!("RAM {load}% used"), &body, eyes::WORRIED);
}

unsafe fn start_study(hwnd: HWND, long: bool) {
    let minutes: u64 = if long { 50 } else { 25 };
    update(|s| {
        s.phase = 1;
        s.long = long;
        s.ends = GetTickCount64() + minutes * 60_000;
    });
    SetTimer(hwnd, STUDY_TIMER, 1000, None);
}

unsafe fn study_tick(hwnd: HWND) {
    let s = state();
    let now = GetTickCount64();
    if s.phase != 0 && now >= s.ends {
        if s.phase == 1 {
            let minutes: u64 = if s.long { 10 } else { 5 };
            update(|s| { s.phase = 2; s.ends = now + minutes * 60_000; });
            show_alert(hwnd, "Study timer", "Break time!", "Great job. Rest your eyes.", eyes::HAPPY);
        } else {
            update(|s| s.phase = 0);
            show_alert(hwnd, "Study timer", "Break over", "Start again from the menu.", eyes::HAPPY);
        }
    }
    if state().phase == 0 { KillTimer(hwnd, STUDY_TIMER); }
    InvalidateRect(hwnd, null(), 0);
}

fn study_text() -> String {
    let secs = (state().ends.saturating_sub(unsafe { GetTickCount64() }) + 999) / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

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
    let weight = if size >= 14.0 { 600 } else { 400 };
    let font = CreateFontW(
        -scale(hwnd, size), 0, 0, 0, weight, 0, 0, 0,
        DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32, 0, wide("Segoe UI").as_ptr());
    let old = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, wide(value).as_ptr(), -1, &mut rect,
        align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
    SelectObject(dc, old);
    DeleteObject(font);
}

unsafe fn rounded(hwnd: HWND, dc: HDC, r: RECT, radius: f32, color: u32) {
    let brush = CreateSolidBrush(color);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let d = scale(hwnd, radius * 2.0);
    RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, d, d);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(brush);
}

unsafe fn picture(hwnd: HWND, dc: HDC, pixels: &[u8], to: RECT, radius: f32) {
    let size = media::ART as i32;
    if pixels.len() != (size * size * 4) as usize { return; }
    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = size;
    info.bmiHeader.biHeight = -size;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let d = scale(hwnd, radius * 2.0);
    let clip = CreateRoundRectRgn(to.left, to.top, to.right + 1, to.bottom + 1, d, d);
    SelectClipRgn(dc, clip);
    SetStretchBltMode(dc, HALFTONE);
    SetBrushOrgEx(dc, 0, 0, null_mut());
    StretchDIBits(dc, to.left, to.top, to.right - to.left, to.bottom - to.top,
        0, 0, size, size, pixels.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
    SelectClipRgn(dc, null_mut());
    DeleteObject(clip);
}

unsafe fn shape(hwnd: HWND, dc: HDC, centre: (f32, f32), points: &[(f32, f32)], color: u32) {
    let p: Vec<POINT> = points.iter()
        .map(|&(x, y)| POINT { x: scale(hwnd, centre.0 + x), y: scale(hwnd, centre.1 + y) })
        .collect();
    let brush = CreateSolidBrush(color);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    Polygon(dc, p.as_ptr(), p.len() as i32);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(brush);
}

unsafe fn controls(hwnd: HWND, dc: HDC, playing: bool) {
    let s = state();
    let accent = ACCENTS[s.accent].1;
    for (i, b) in BUTTONS.iter().enumerate() {
        let back = if i == 1 {
            if s.hot == 1 { WHITE } else { accent }
        } else if s.hot == i { HOVER } else { CARD };
        rounded(hwnd, dc, area(hwnd, b[0], b[1], b[2], b[3]), 16.0, back);
    }
    let c = BUTTONS.map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0));
    shape(hwnd, dc, c[0], &[(-6.0, -6.0), (-4.0, -6.0), (-4.0, 6.0), (-6.0, 6.0)], WHITE);
    shape(hwnd, dc, c[0], &[(6.0, -6.0), (6.0, 6.0), (-3.0, 0.0)], WHITE);
    if playing {
        shape(hwnd, dc, c[1], &[(-5.0, -6.0), (-2.0, -6.0), (-2.0, 6.0), (-5.0, 6.0)], BLACK);
        shape(hwnd, dc, c[1], &[(2.0, -6.0), (5.0, -6.0), (5.0, 6.0), (2.0, 6.0)], BLACK);
    } else {
        shape(hwnd, dc, c[1], &[(-4.0, -7.0), (7.0, 0.0), (-4.0, 7.0)], BLACK);
    }
    shape(hwnd, dc, c[2], &[(-6.0, -6.0), (3.0, 0.0), (-6.0, 6.0)], WHITE);
    shape(hwnd, dc, c[2], &[(4.0, -6.0), (6.0, -6.0), (6.0, 6.0), (4.0, 6.0)], WHITE);
}

unsafe fn stats(hwnd: HWND, dc: HDC, y: f32) {
    let line = extras::line();
    let parts: Vec<&str> = line.split("     ").collect();
    if parts.len() < 3 { return; }
    for (i, x) in [20.0f32, 154.0].iter().enumerate() {
        let x = *x;
        let mut words = parts[i].split_whitespace();
        let label = words.next().unwrap_or("");
        let value = words.next().unwrap_or("");
        let percent = value.trim_end_matches('%').parse::<f32>().unwrap_or(0.0).min(100.0);
        text(hwnd, dc, label, area(hwnd, x, y, x + 112.0, y + 16.0), 12.0, GREY, DT_LEFT);
        text(hwnd, dc, value, area(hwnd, x, y, x + 112.0, y + 16.0), 12.0, WHITE, DT_RIGHT);
        rounded(hwnd, dc, area(hwnd, x, y + 20.0, x + 112.0, y + 24.0), 2.0, HOVER);
        if percent > 0.0 {
            let end = x + (112.0 * percent / 100.0).max(4.0);
            rounded(hwnd, dc, area(hwnd, x, y + 20.0, end, y + 24.0), 2.0, ACCENTS[state().accent].1);
        }
    }
    text(hwnd, dc, parts[2], area(hwnd, 286.0, y, 400.0, y + 24.0), 12.0, GREY, DT_RIGHT);
}

unsafe fn clip_list(hwnd: HWND, dc: HDC) {
    let s = state();
    let top = clip_top();
    for i in 0..clip_count() {
        let line = CLIPS.with(|c| c.borrow()[i].split_whitespace().take(20)
            .collect::<Vec<_>>().join(" "));
        let y = top + i as f32 * 26.0;
        let back = if s.hot == CLIP_BUTTON + i { HOVER } else { CARD };
        rounded(hwnd, dc, area(hwnd, 12.0, y, 408.0, y + 22.0), 7.0, back);
        text(hwnd, dc, &line, area(hwnd, 22.0, y, 350.0, y + 22.0), 12.0, WHITE, DT_LEFT);
        text(hwnd, dc, "copy", area(hwnd, 356.0, y, 398.0, y + 22.0), 11.0, GREY, DT_RIGHT);
    }
}

unsafe fn small_notch(hwnd: HWND, dc: HDC, track: Option<&Track>) {
    let s = state();
    let accent = ACCENTS[s.accent].1;
    if eyes::visible() {
        eyes::draw(hwnd, dc);
        if eyes::is_asleep() {
            let left = if s.phase != 0 { study_text() } else { clock_text() };
            text(hwnd, dc, &left, area(hwnd, 6.0, 0.0, 52.0, 28.0), 11.0, GREY, DT_CENTER);
            text(hwnd, dc, "z z", area(hwnd, 128.0, 0.0, 164.0, 22.0), 11.0, accent, DT_CENTER);
        }
        return;
    }
    let (middle, color) = if s.phase != 0 { (study_text(), accent) } else { (clock_text(), WHITE) };
    text(hwnd, dc, &middle, area(hwnd, 0.0, 0.0, 170.0, 28.0), 14.0, color, DT_CENTER);
    if let Some(t) = track {
        if let Some(art) = &t.art { picture(hwnd, dc, art, area(hwnd, 12.0, 4.0, 32.0, 24.0), 6.0); }
        if t.playing {
            rounded(hwnd, dc, area(hwnd, 148.0, 11.0, 154.0, 17.0), 3.0, accent);
        }
    }
}

unsafe fn draw(hwnd: HWND, dc: HDC, track: Option<&Track>) {
    let s = state();
    let accent = ACCENTS[s.accent].1;
    let track = track.filter(|_| s.music);
    if s.progress <= 0.01 {
        small_notch(hwnd, dc, track);
        return;
    }
    if s.progress < 0.99 { return; }

    let right = match s.phase {
        1 => format!("Study {}", study_text()),
        2 => format!("Break {}", study_text()),
        _ => date_text(),
    };
    text(hwnd, dc, &clock_text(), area(hwnd, 20.0, 8.0, 140.0, 34.0), 19.0, WHITE, DT_LEFT);
    text(hwnd, dc, &right, area(hwnd, 140.0, 8.0, 400.0, 34.0), 12.0, GREY, DT_RIGHT);
    if s.stats { stats(hwnd, dc, if has_card() { 138.0 } else { 44.0 }); }
    clip_list(hwnd, dc);
        quick::draw(hwnd, dc, full_height() - 34.0, s.hot);
    if !has_card() { return; }
    rounded(hwnd, dc, area(hwnd, 12.0, 40.0, 408.0, 130.0), 16.0, CARD);

    if let Some((app, title, body)) = toast() {
        rounded(hwnd, dc, area(hwnd, 22.0, 52.0, 26.0, 118.0), 2.0, accent);
        text(hwnd, dc, &app, area(hwnd, 38.0, 48.0, 396.0, 68.0), 12.0, accent, DT_LEFT);
        text(hwnd, dc, &title, area(hwnd, 38.0, 70.0, 396.0, 96.0), 15.0, WHITE, DT_LEFT);
        text(hwnd, dc, &body, area(hwnd, 38.0, 98.0, 396.0, 120.0), 12.0, GREY, DT_LEFT);
        return;
    }
    let Some(t) = track else {
        text(hwnd, dc, "Nothing playing", area(hwnd, 12.0, 40.0, 408.0, 130.0), 14.0, GREY, DT_CENTER);
        return;
    };
    let art_area = area(hwnd, 22.0, 49.0, 94.0, 121.0);
    match &t.art {
        Some(art) => picture(hwnd, dc, art, art_area, 12.0),
        None => text(hwnd, dc, "♪", art_area, 34.0, accent, DT_CENTER),
    }
    text(hwnd, dc, &t.title, area(hwnd, 112.0, 48.0, 396.0, 70.0), 15.0, WHITE, DT_LEFT);
    text(hwnd, dc, &t.artist, area(hwnd, 112.0, 70.0, 396.0, 89.0), 12.0, GREY, DT_LEFT);
    controls(hwnd, dc, t.playing);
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

unsafe fn inside(hwnd: HWND, x: i32, y: i32, r: [f32; 4]) -> bool {
    let a = area(hwnd, r[0], r[1], r[2], r[3]);
    x >= a.left && x < a.right && y >= a.top && y < a.bottom
}

unsafe fn button_at(hwnd: HWND, x: i32, y: i32) -> usize {
    let s = state();
    if s.progress < 0.99 { return NO_BUTTON; }
        for i in 0..4 {
        if inside(hwnd, x, y, quick::rect(i, full_height() - 34.0)) { return quick::FIRST + i; }
    }
    let top = clip_top();
    for i in 0..clip_count() {
        let row = top + i as f32 * 26.0;
        if inside(hwnd, x, y, [12.0, row, 408.0, row + 22.0]) { return CLIP_BUTTON + i; }
    }
    if !s.music || toast().is_some() || TRACK.with(|t| t.borrow().is_none()) { return NO_BUTTON; }
    for (i, b) in BUTTONS.iter().enumerate() {
        if inside(hwnd, x, y, *b) { return i; }
    }
    NO_BUTTON
}

unsafe fn menu(hwnd: HWND) {
    let s = state();
    let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
    let root = CreatePopupMenu();
    let colors = CreatePopupMenu();
    let times = CreatePopupMenu();
    let sleeps = CreatePopupMenu();
    let study = CreatePopupMenu();
    for (i, (name, _)) in ACCENTS.iter().enumerate() {
        AppendMenuW(colors, check(s.accent == i), 10 + i, wide(name).as_ptr());
    }
    for (i, sec) in [3u32, 5, 8].iter().enumerate() {
        AppendMenuW(times, check(s.seconds == *sec), 20 + i, wide(&format!("{sec} seconds")).as_ptr());
    }
    for (i, (name, sec)) in [("30 seconds", 30u32), ("45 seconds", 45), ("2 minutes", 120), ("Never", 0)]
        .iter().enumerate() {
        AppendMenuW(sleeps, check(s.sleep == *sec), 30 + i, wide(name).as_ptr());
    }
    AppendMenuW(study, MF_STRING, 40, wide("Start 25 min (5 min break)").as_ptr());
    AppendMenuW(study, MF_STRING, 41, wide("Start 50 min (10 min break)").as_ptr());
    AppendMenuW(study, MF_STRING, 42, wide("Stop").as_ptr());

    AppendMenuW(root, MF_POPUP, study as usize, wide("Study timer").as_ptr());
    AppendMenuW(root, MF_SEPARATOR, 0, null());
    AppendMenuW(root, check(s.music), 5, wide("Music").as_ptr());
    AppendMenuW(root, check(s.stats), 6, wide("System stats").as_ptr());
    AppendMenuW(root, check(s.notices), 7, wide("Notifications").as_ptr());
    AppendMenuW(root, check(s.hide), 8, wide("Hide notification text").as_ptr());
    AppendMenuW(root, MF_POPUP, times as usize, wide("Banner time").as_ptr());
    AppendMenuW(root, check(s.ram_alert), 9, wide("RAM alert").as_ptr());
    AppendMenuW(root, MF_STRING, 45, wide("Show RAM alert now").as_ptr());
    AppendMenuW(root, check(s.clips), 43, wide("Clipboard list").as_ptr());
    AppendMenuW(root, MF_STRING, 44, wide("Clear clipboard list").as_ptr());
    AppendMenuW(root, MF_SEPARATOR, 0, null());
    AppendMenuW(root, MF_POPUP, sleeps as usize, wide("Eyes sleep after").as_ptr());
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
        5 => {
            update(|s| s.music = !s.music);
            if state().music { start_media(hwnd); }
        }
        6 => {
            update(|s| s.stats = !s.stats);
            if state().stats && state().expanded { start_stats(hwnd); }
            else { KillTimer(hwnd, STATS_TIMER); }
        }
        7 => {
            update(|s| s.notices = !s.notices);
            if state().notices { start_notices(hwnd); } else { notify::clear(); }
        }
        8 => update(|s| s.hide = !s.hide),
        9 => update(|s| s.ram_alert = !s.ram_alert),
        10..=13 => {
            update(|s| s.accent = choice - 10);
            tray(hwnd, NIM_MODIFY);
        }
        20..=22 => update(|s| s.seconds = [3, 5, 8][choice - 20]),
        30..=33 => update(|s| s.sleep = [30, 45, 120, 0][choice - 30]),
        40 => start_study(hwnd, false),
        41 => start_study(hwnd, true),
        42 => {
            update(|s| s.phase = 0);
            KillTimer(hwnd, STUDY_TIMER);
        }
        43 => {
            update(|s| s.clips = !s.clips);
            if !state().clips { CLIPS.with(|c| c.borrow_mut().clear()); }
        }
        44 => CLIPS.with(|c| c.borrow_mut().clear()),
        45 => { check_ram(hwnd, true); return; }
        _ => return,
    }
    layout(hwnd);
    save_settings();
}
/// Hides the notch in full screen until the pointer touches the top.
unsafe fn full_screen_check(hwnd: HWND) {
    let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    let front = GetForegroundWindow();
    let mut full = false;
    if !front.is_null() && front != hwnd && IsIconic(front) == 0 {
        let mut name = [0u16; 64];
        let n = GetClassNameW(front, name.as_mut_ptr(), 64).max(0) as usize;
        let class = String::from_utf16_lossy(&name[..n]);
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(front, &mut r);
        // A maximised window still has a title bar, a full screen one does not.
        let titled = GetWindowLongW(front, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION;
        full = !titled && !["Progman", "WorkerW"].contains(&class.as_str())
            && r.left <= 0 && r.top <= 0 && r.right >= sw && r.bottom >= sh;
    }
    let shown = IsWindowVisible(hwnd) != 0;
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    let reach = if shown { scale(hwnd, 30.0) } else { 1 };
    let at_top = (p.x - sw / 2).abs() < scale(hwnd, 100.0) && p.y <= reach;
    let s = state();
    let want = !full || at_top || s.tracking || s.expanded || s.progress > 0.0;
    if want != shown {
        ShowWindow(hwnd, if want { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_TIMER if wp == ANIM_TIMER => animate(hwnd),
        WM_TIMER if wp == CLOCK_TIMER => tick(hwnd),
        WM_TIMER if wp == eyes::TIMER => {             full_screen_check(hwnd);             eyes::tick(hwnd, state().sleep as u64 * 1000);         }
        WM_TIMER if wp == STUDY_TIMER => study_tick(hwnd),
        WM_TIMER if wp == RAM_TIMER => check_ram(hwnd, false),
        WM_TIMER if wp == STATS_TIMER => {
            extras::refresh();
            InvalidateRect(hwnd, null(), 0);
        }
        WM_TIMER if wp == BANNER_TIMER => {
            KillTimer(hwnd, BANNER_TIMER);
            notify::clear();
            ALERT.with(|a| *a.borrow_mut() = None);
            let mood = state().mood;
            update(|s| s.mood = 0);
            if mood != 0 { eyes::react(hwnd, mood); }
            if !state().tracking { set_expanded(hwnd, false); }
            layout(hwnd);
        }
        WM_CLIPBOARDUPDATE => {
            if state().clips {
                if let Some(value) = tools::read_clipboard(hwnd) {
                    if !value.trim().is_empty() {
                        CLIPS.with(|c| {
                            let mut list = c.borrow_mut();
                            list.retain(|old| *old != value);
                            list.insert(0, value);
                            list.truncate(3);
                        });
                        if state().expanded { layout(hwnd); }
                    }
                }
            }
        }
        WM_TIMECHANGE => tick(hwnd),
        WM_POWERBROADCAST => { tick(hwnd); return 1; }
        notify::MESSAGE => {
            if state().notices {
                set_expanded(hwnd, true);
                SetTimer(hwnd, BANNER_TIMER, state().seconds * 1000, None);
                layout(hwnd);
            } else {
                notify::clear();
            }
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
                // First hover only wakes sleeping eyes.
                if !eyes::wake(hwnd) && state().hover { set_expanded(hwnd, true); }
            }
            let hot = button_at(hwnd, x, y);
            if hot != state().hot {
                update(|s| s.hot = hot);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        MOUSE_LEAVE => {
            update(|s| { s.tracking = false; s.hot = NO_BUTTON; });
            set_expanded(hwnd, false);
        }
        WM_LBUTTONUP => {
            let button = button_at(hwnd, x, y);
            if button == NO_BUTTON {
                let s = state();
                set_expanded(hwnd, s.hover || !s.expanded);
                            } else if button >= quick::FIRST {
                quick::press(hwnd, button - quick::FIRST);
            } else if button >= CLIP_BUTTON {
                let value = CLIPS.with(|c| c.borrow().get(button - CLIP_BUTTON).cloned());
                if let Some(value) = value { tools::write_clipboard(hwnd, &value); }
            } else {
                let cmd = match button { 0 => Cmd::Previous, 1 => Cmd::PlayPause, _ => Cmd::Next };
                if let Some(sender) = MEDIA.get() { let _ = sender.send(cmd); }
            }
        }
                WM_MOUSEWHEEL => quick::wheel(state().hot, ((wp >> 16) & 0xFFFF) as u16 as i16 > 0),
        WM_RBUTTONUP => menu(hwnd),
        WM_TRAY => {
            if lp as u32 == WM_LBUTTONUP || lp as u32 == WM_RBUTTONUP { menu(hwnd); }
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => layout(hwnd),
        WM_DESTROY => {
            RemoveClipboardFormatListener(hwnd);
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
        eyes::start(hwnd);
        AddClipboardFormatListener(hwnd);
        SetTimer(hwnd, RAM_TIMER, 30_000, None);
        if state().notices { start_notices(hwnd); }
        if state().music { start_media(hwnd); }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
