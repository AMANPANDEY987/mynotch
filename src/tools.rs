//! RAM check and clipboard helpers.
use std::collections::HashMap;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE},
    System::{
        DataExchange::*,
        Diagnostics::ToolHelp::*,
        Memory::*,
        ProcessStatus::*,
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

const TEXT: u32 = 13; // CF_UNICODETEXT
const LIMIT: usize = 20_000;

pub unsafe fn ram_load() -> u32 {
    let mut m: MEMORYSTATUSEX = std::mem::zeroed();
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    GlobalMemoryStatusEx(&mut m);
    m.dwMemoryLoad
}

/// The app using the most RAM (all its processes added together), in MB.
pub unsafe fn biggest_app() -> Option<(String, u64)> {
    let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if snap == INVALID_HANDLE_VALUE { return None; }
    let mut apps: HashMap<String, u64> = HashMap::new();
    let mut entry: PROCESSENTRY32W = std::mem::zeroed();
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut more = Process32FirstW(snap, &mut entry);
    while more != 0 {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
        if !process.is_null() {
            let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if GetProcessMemoryInfo(process, &mut c, size) != 0 {
                let len = entry.szExeFile.iter().position(|&x| x == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                *apps.entry(name).or_insert(0) += c.WorkingSetSize as u64;
            }
            CloseHandle(process);
        }
        more = Process32NextW(snap, &mut entry);
    }
    CloseHandle(snap);
    apps.into_iter().max_by_key(|a| a.1).map(|(n, b)| (n, b >> 20))
}

pub unsafe fn read_clipboard(hwnd: HWND) -> Option<String> {
    // Password managers mark private copies with this format.
    let name = crate::wide("ExcludeClipboardContentFromMonitorProcessing");
    let private = RegisterClipboardFormatW(name.as_ptr());
    if IsClipboardFormatAvailable(private) != 0 || IsClipboardFormatAvailable(TEXT) == 0 {
        return None;
    }
    if OpenClipboard(hwnd) == 0 { return None; }
    let mut out = None;
    let handle = GetClipboardData(TEXT);
    if !handle.is_null() {
        let p = GlobalLock(handle) as *const u16;
        if !p.is_null() {
            let max = (GlobalSize(handle) / 2).min(LIMIT);
            let data = std::slice::from_raw_parts(p, max);
            if let Some(len) = data.iter().position(|&x| x == 0) {
                out = Some(String::from_utf16_lossy(&data[..len]));
            }
            GlobalUnlock(handle);
        }
    }
    CloseClipboard();
    out
}

pub unsafe fn write_clipboard(hwnd: HWND, value: &str) {
    let data = crate::wide(value);
    if OpenClipboard(hwnd) == 0 { return; }
    EmptyClipboard();
    let memory = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
    if !memory.is_null() {
        let p = GlobalLock(memory) as *mut u16;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(memory);
            SetClipboardData(TEXT, memory);
        }
    }
    CloseClipboard();
}
