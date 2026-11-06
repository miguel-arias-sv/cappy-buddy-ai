//! Windows shell: a layered always-on-top window, a tray icon and folder watchers. No polling loop
//! and no browser engine, which is what keeps an always-visible character this cheap.

use buddy_core::model::{active_count, eta_text};
use buddy_core::sprite::{self, Canvas, ART_H, ART_W};
use buddy_core::track::{Alert, Tracker};
use buddy_core::{collect, now_ms, paths, Activity, Entry, Mood, NativeProbe};
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_CHANGED: u32 = WM_APP + 2;
const T_FRAME: usize = 1;
const T_RESCAN: usize = 2;
const T_LIVE: usize = 3;
const LIVENESS_MS: u32 = 30_000;
const RESCAN_DELAY_MS: u32 = 150;
const MAX_LOG_BYTES: u64 = 1_000_000;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
const FILE_LIST_DIRECTORY: u32 = 1;
const ULW_ALPHA: u32 = 2;
const AC_SRC_ALPHA: u8 = 1;

struct App {
    hwnd: HWND,
    log_path: PathBuf,
    position_path: PathBuf,
    scale: usize,
    width: i32,
    height: i32,
    memdc: HDC,
    bits: *mut u32,
    frame: u32,
    mood: Mood,
    forced: Option<Mood>,
    entries: Vec<Entry>,
    tracker: Tracker,
    visible: bool,
    nid: NOTIFYICONDATAW,
    hicon: HICON,
    taskbar_msg: u32,
}

static APP: AtomicPtr<App> = AtomicPtr::new(null_mut());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_text(dst: &mut [u16], s: &str) {
    dst.fill(0);
    let room = dst.len() - 1;
    for (slot, c) in dst[..room].iter_mut().zip(s.encode_utf16()) {
        *slot = c;
    }
}

fn log_line(path: &Path, line: &str) {
    if fs::metadata(path).map(|m| m.len() > MAX_LOG_BYTES).unwrap_or(false) {
        let _ = fs::rename(path, path.with_extension("old.log"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {line}", now_ms() / 1000);
    }
}

impl App {
    fn scan(&mut self) {
        let now = now_ms();
        let entries = collect(&NativeProbe::new(), &self.entries, now);
        let update = self.tracker.update(&entries, now);
        self.entries = entries;
        for c in update.changes {
            log_line(&self.log_path, &format!("{}: {}", c.activity.label(), c.name));
        }
        for a in update.alerts {
            let (title, body) = match a {
                Alert::NeedsYou { name } => ("Needs you".to_string(), name),
                Alert::Failed { name } => ("Something went wrong".to_string(), name),
                Alert::Finished { name, secs } => (format!("Finished after {} min", secs.div_ceil(60)), name),
            };
            unsafe { self.toast(&title, &body) };
        }
        self.refresh(true);
    }

    fn refresh(&mut self, tray: bool) {
        let mood = self.forced.unwrap_or_else(|| self.tracker.mood(&self.entries, now_ms()));
        let changed = mood != self.mood;
        self.mood = mood;
        unsafe {
            if changed && self.visible {
                SetTimer(self.hwnd, T_FRAME, sprite::frame_ms(mood), None);
                self.frame = 0;
            }
            if tray || changed {
                self.update_tray(changed);
            }
        }
        self.render();
    }

    unsafe fn update_tray(&mut self, new_icon: bool) {
        if new_icon {
            let old = self.hicon;
            self.hicon = make_icon(self.mood);
            self.nid.hIcon = self.hicon;
            if !old.is_null() {
                DestroyIcon(old);
            }
        }
        let now = now_ms();
        let mut tip = format!("{} active", active_count(&self.entries));
        for e in self.entries.iter().filter(|e| e.activity.is_active()) {
            tip.push_str(&format!("\n{}: {}", e.activity.label(), e.name));
            if let Some(t) = e.eta_ms {
                tip.push_str(&format!(" ({})", eta_text(t, now)));
            }
        }
        copy_text(&mut self.nid.szTip, &tip);
        Shell_NotifyIconW(NIM_MODIFY, &self.nid);
    }

    unsafe fn toast(&mut self, title: &str, body: &str) {
        let mut n = self.nid;
        n.uFlags |= NIF_INFO;
        copy_text(&mut n.szInfoTitle, title);
        copy_text(&mut n.szInfo, body);
        n.dwInfoFlags = NIIF_NONE;
        Shell_NotifyIconW(NIM_MODIFY, &n);
    }

    fn render(&mut self) {
        if !self.visible {
            return;
        }
        let mut c = Canvas::new();
        sprite::draw(&mut c, self.mood, self.frame);
        let waiting = self.entries.iter().any(|e| e.activity == Activity::NeedsYou);
        sprite::draw_count(&mut c, active_count(&self.entries), waiting);
        let s = self.scale;
        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, ART_W * s * ART_H * s);
            for y in 0..ART_H {
                for x in 0..ART_W {
                    let p = c.px[y * ART_W + x];
                    for yy in 0..s {
                        let row = (y * s + yy) * ART_W * s + x * s;
                        dst[row..row + s].fill(p);
                    }
                }
            }
            let size = SIZE { cx: self.width, cy: self.height };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };
            UpdateLayeredWindow(self.hwnd, null_mut(), null(), &size, self.memdc, &src, 0, &blend, ULW_ALPHA);
        }
    }

    unsafe fn toggle(&mut self) {
        self.visible = !self.visible;
        ShowWindow(self.hwnd, if self.visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        if self.visible {
            SetTimer(self.hwnd, T_FRAME, sprite::frame_ms(self.mood), None);
            self.render();
        } else {
            KillTimer(self.hwnd, T_FRAME);
        }
    }

    unsafe fn menu(&mut self) {
        let m = CreatePopupMenu();
        let label = wide(if self.visible { "Hide" } else { "Show" });
        let quit = wide("Quit");
        AppendMenuW(m, MF_STRING, 1, label.as_ptr());
        AppendMenuW(m, MF_STRING, 2, quit.as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(self.hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, self.hwnd, null());
        DestroyMenu(m);
        match cmd {
            1 => self.toggle(),
            2 => {
                DestroyWindow(self.hwnd);
            }
            _ => {}
        }
    }

    unsafe fn save_position(&self) {
        let mut r: RECT = zeroed();
        if GetWindowRect(self.hwnd, &mut r) != 0 {
            let _ = fs::write(&self.position_path, format!("{} {}", r.left, r.top));
        }
    }
}

unsafe fn make_icon(mood: Mood) -> HICON {
    const N: usize = 32;
    let mut c = Canvas::new();
    sprite::draw(&mut c, mood, 0);
    let (cx, cy, side) = sprite::ICON_CROP;
    let bi = bitmap_info(N as i32, N as i32);
    let mut bits: *mut c_void = null_mut();
    let color = CreateDIBSection(null_mut(), &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let dst = std::slice::from_raw_parts_mut(bits as *mut u32, N * N);
    for y in 0..N {
        for x in 0..N {
            dst[y * N + x] = c.px[(cy + y * side / N) * ART_W + cx + x * side / N];
        }
    }
    if let Some(dot) = sprite::mood_dot(mood) {
        for y in N - 12..N {
            for x in N - 12..N {
                dst[y * N + x] = dot;
            }
        }
    }
    let mask_bits = [0u8; N * N / 8];
    let mask = CreateBitmap(N as i32, N as i32, 1, 1, mask_bits.as_ptr() as *const c_void);
    let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info);
    DeleteObject(mask);
    DeleteObject(color);
    icon
}

fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    let mut bi: BITMAPINFO = unsafe { zeroed() };
    bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h; // Top-down rows.
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = APP.load(Ordering::Relaxed);
    if app.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let app = &mut *app;
    if msg != 0 && msg == app.taskbar_msg {
        // Explorer restarted, which removes every tray icon.
        Shell_NotifyIconW(NIM_ADD, &app.nid);
        return 0;
    }
    match msg {
        WM_NCHITTEST => return HTCAPTION as LRESULT, // Drag from anywhere.
        WM_NCRBUTTONUP => app.menu(),
        WM_EXITSIZEMOVE => app.save_position(),
        WM_TIMER => match wp {
            T_FRAME => {
                app.frame = app.frame.wrapping_add(1);
                app.refresh(false);
            }
            T_RESCAN => {
                KillTimer(hwnd, T_RESCAN);
                app.scan();
            }
            T_LIVE => app.scan(),
            _ => {}
        },
        WM_CHANGED => {
            SetTimer(hwnd, T_RESCAN, RESCAN_DELAY_MS, None);
        }
        WM_TRAY => match lp as u32 {
            WM_LBUTTONUP => app.toggle(),
            WM_RBUTTONUP => app.menu(),
            _ => {}
        },
        WM_POWERBROADCAST if wp == PBT_APMRESUMEAUTOMATIC => {
            log_line(&app.log_path, "resumed from sleep");
            app.scan();
        }
        WM_DESTROY => {
            Shell_NotifyIconW(NIM_DELETE, &app.nid);
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

/// Sleeps in the kernel until the folder changes, then asks the window to rescan.
fn watch(dir: PathBuf, hwnd: isize) {
    unsafe {
        let wdir = wide(&dir.to_string_lossy());
        let h = CreateFileW(
            wdir.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return; // The periodic scan still covers this folder.
        }
        let mut buf = [0u32; 512];
        loop {
            let mut got = 0u32;
            let ok = ReadDirectoryChangesW(
                h,
                buf.as_mut_ptr() as *mut c_void,
                (buf.len() * 4) as u32,
                0,
                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE,
                &mut got,
                null_mut(),
                None,
            );
            if ok == 0 {
                return;
            }
            PostMessageW(hwnd as HWND, WM_CHANGED, 0, 0);
        }
    }
}

fn parse_mood(name: &str) -> Option<Mood> {
    Some(match name {
        "sleep" => Mood::Sleep,
        "work" => Mood::Work,
        "quiet" => Mood::Quiet,
        "wait" => Mood::Wait,
        "happy" => Mood::Happy,
        "worried" => Mood::Worried,
        "unknown" => Mood::Unknown,
        _ => return None,
    })
}

unsafe fn start_position(path: &Path, width: i32, height: i32) -> (i32, i32) {
    let saved = fs::read_to_string(path).ok().and_then(|s| {
        let mut it = s.split_whitespace().map(|v| v.parse::<i32>().ok());
        Some((it.next()??, it.next()??))
    });
    if let Some((x, y)) = saved {
        let centre = POINT { x: x + width / 2, y: y + height / 2 };
        if !MonitorFromPoint(centre, MONITOR_DEFAULTTONULL).is_null() {
            return (x, y);
        }
    }
    let mut wa: RECT = zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut c_void, 0);
    (wa.right - width - 24, wa.bottom - height - 24)
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let forced = args
        .iter()
        .position(|a| a == "--mood")
        .and_then(|i| args.get(i + 1))
        .and_then(|m| parse_mood(m));
    let data = paths::data_dir();
    let reports = paths::reports_dir();
    let _ = fs::create_dir_all(&reports);

    unsafe {
        let mutex_name = wide("Local\\AIServiceBuddy");
        let _instance = CreateMutexW(null(), 0, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return; // One capybara is plenty.
        }

        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(null());
        let class = wide("AIServiceBuddy");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_HAND);
        RegisterClassW(&wc);

        let dpi = GetDpiForSystem() as usize;
        let scale = ((dpi * 5 / 2 + 48) / 96).max(2);
        let (width, height) = ((ART_W * scale) as i32, (ART_H * scale) as i32);
        let position_path = data.join("position.txt");
        let (x, y) = start_position(&position_path, width, height);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );

        let bi = bitmap_info(width, height);
        let screen = GetDC(null_mut());
        let memdc = CreateCompatibleDC(screen);
        ReleaseDC(null_mut(), screen);
        let mut bits: *mut c_void = null_mut();
        let dib = CreateDIBSection(memdc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        SelectObject(memdc, dib);

        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;

        let taskbar = wide("TaskbarCreated");
        let mood = forced.unwrap_or(Mood::Sleep);
        let mut app = Box::new(App {
            hwnd,
            log_path: data.join("activity.log"),
            position_path,
            scale,
            width,
            height,
            memdc,
            bits: bits as *mut u32,
            frame: 0,
            mood,
            forced,
            entries: Vec::new(),
            tracker: Tracker::new(),
            visible: true,
            nid,
            hicon: null_mut(),
            taskbar_msg: RegisterWindowMessageW(taskbar.as_ptr()),
        });
        app.hicon = make_icon(mood);
        app.nid.hIcon = app.hicon;
        Shell_NotifyIconW(NIM_ADD, &app.nid);
        let ptr = Box::into_raw(app);
        APP.store(ptr, Ordering::Relaxed);

        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        (*ptr).scan();
        (*ptr).render();
        SetTimer(hwnd, T_FRAME, sprite::frame_ms((*ptr).mood), None);
        SetTimer(hwnd, T_LIVE, LIVENESS_MS, None);

        let handle = hwnd as isize;
        for dir in [paths::claude_sessions_dir(), reports] {
            std::thread::spawn(move || watch(dir, handle));
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
