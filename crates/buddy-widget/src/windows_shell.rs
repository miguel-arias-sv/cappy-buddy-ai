//! Windows shell: a layered always-on-top window, a tray icon, a hover panel and folder watchers.
//! There is no browser engine, and nothing is polled while everything sleeps, which is what keeps
//! an always-visible character this cheap.

use buddy_core::bubble::{self, Bubble, PanelItem};
use buddy_core::history::{self, Estimator};
use buddy_core::model::{active_count, eta_text};
use buddy_core::settings::Settings;
use buddy_core::sources::claude_limits;
use buddy_core::sources::claude_usage;
use buddy_core::sources::claude_transcript::Insights;
use buddy_core::sprite::{self, Canvas, ART_H, ART_W};
use buddy_core::track::{Alert, Tracker};
use buddy_core::{collect, now_ms, paths, Activity, Entry, Mood, NativeProbe};
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::{size_of, zeroed};
use std::panic::{catch_unwind, set_hook, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_CHANGED: u32 = WM_APP + 2;
const T_FRAME: usize = 1;
const T_RESCAN: usize = 2;
const T_LIVE: usize = 3;
const T_PROGRESS: usize = 4;
const T_DWELL: usize = 5;
const LIVENESS_MS: u32 = 30_000;
/// Only runs while something is active.
const PROGRESS_MS: u32 = 5_000;
const RESCAN_DELAY_MS: u32 = 150;
const MAX_LOG_BYTES: u64 = 1_000_000;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
const FILE_LIST_DIRECTORY: u32 = 1;
const ULW_ALPHA: u32 = 2;
const AC_SRC_ALPHA: u8 = 1;
const MENU_TOGGLE: i32 = 1;
const MENU_QUIT: i32 = 2;
const MENU_DETAILS: i32 = 3;
const MENU_LIMITS: i32 = 4;

const PANEL_WIDTH: i32 = 360;
const PANEL_PAD: i32 = 14;
const PANEL_MAX_ITEMS: usize = 4;
const PANEL_ALPHA: u8 = 252;
const PANEL_BG: u32 = 0x00302428; // Colours here are 0x00BBGGRR.
const PANEL_TEXT: u32 = 0x00E8F0F4;
const PANEL_DIM: u32 = 0x00B0B8C0;
const PANEL_TITLE: u32 = 0x0080D0FF;

static ESTIMATOR: OnceLock<Estimator> = OnceLock::new();
/// How local work moves Claude's weekly limit, learned once in the background.
static WEEKLY: OnceLock<Option<claude_usage::Model>> = OnceLock::new();
/// The last weekly estimate and when it was made, so a hover doesn't re-read transcripts each time.
static WEEKLY_NOW: std::sync::Mutex<Option<(u64, claude_limits::Limits)>> = std::sync::Mutex::new(None);
const ESTIMATE_KEEP_MS: u64 = 30_000;

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Title,
    Body,
    Dim,
}

struct PanelLine {
    text: Vec<u16>,
    ink: Ink,
    rect: RECT,
}

struct App {
    hwnd: HWND,
    panel: HWND,
    log_path: PathBuf,
    position_path: PathBuf,
    projects: PathBuf,
    settings: Settings,
    dpi: i32,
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
    insights: Insights,
    bubble: Option<Bubble>,
    progress_timer: bool,
    hovering: bool,
    panel_open: bool,
    panel_lines: Vec<PanelLine>,
    title_font: HFONT,
    body_font: HFONT,
    visible: bool,
    nid: NOTIFYICONDATAW,
    hicon: HICON,
    taskbar_msg: u32,
}

static APP: AtomicPtr<App> = AtomicPtr::new(null_mut());
static CRASHES_LOGGED: AtomicU32 = AtomicU32::new(0);
const MAX_CRASH_LINES: u32 = 20;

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

/// Records state changes and session names only, never message text.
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
        let mut entries = collect(&NativeProbe::new(), &self.entries, now, self.settings.session_details);
        if self.settings.session_details {
            self.insights.enrich(&mut entries, &self.projects);
        }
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
        self.after_update();
    }

    /// Runs every few seconds while something is active, to pick up task-list progress.
    fn tick(&mut self) {
        if self.settings.session_details {
            self.insights.enrich(&mut self.entries, &self.projects);
        }
        self.after_update();
    }

    fn after_update(&mut self) {
        let active = active_count(&self.entries) > 0;
        unsafe {
            if active != self.progress_timer {
                self.progress_timer = active;
                if active {
                    SetTimer(self.hwnd, T_PROGRESS, PROGRESS_MS, None);
                } else {
                    KillTimer(self.hwnd, T_PROGRESS);
                }
            }
            if self.panel_open {
                self.show_panel();
            }
        }
        self.refresh(true);
    }

    fn refresh(&mut self, tray: bool) {
        let now = now_ms();
        let mood = self.forced.unwrap_or_else(|| self.tracker.mood(&self.entries, now));
        let changed = mood != self.mood;
        self.mood = mood;
        if tray || changed {
            self.bubble = bubble::compose(&self.entries, mood, &self.tracker, ESTIMATOR.get(), now);
        }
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
        sprite::finish(&mut c);
        if let Some(b) = &self.bubble {
            sprite::draw_bubble(&mut c, &b.top, b.bottom.as_deref(), b.alert);
        }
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
            self.hide_panel();
        }
    }

    unsafe fn menu(&mut self) {
        let m = CreatePopupMenu();
        let label = wide(if self.visible { "Hide" } else { "Show" });
        let details = wide("Read session details");
        let quit = wide("Quit");
        AppendMenuW(m, MF_STRING, MENU_TOGGLE as usize, label.as_ptr());
        let check = if self.settings.session_details { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(m, MF_STRING | check, MENU_DETAILS as usize, details.as_ptr());
        let limits = wide("Show Claude limits");
        let check = if self.settings.plan_limits { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(m, MF_STRING | check, MENU_LIMITS as usize, limits.as_ptr());
        AppendMenuW(m, MF_STRING, MENU_QUIT as usize, quit.as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(self.hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, self.hwnd, null());
        DestroyMenu(m);
        match cmd {
            MENU_TOGGLE => self.toggle(),
            MENU_QUIT => {
                DestroyWindow(self.hwnd);
            }
            MENU_DETAILS => {
                self.settings.session_details = !self.settings.session_details;
                self.settings.save();
                self.insights = Insights::new();
                self.scan();
            }
            MENU_LIMITS => {
                self.settings.plan_limits = !self.settings.plan_limits;
                self.settings.save();
                *WEEKLY_NOW.lock().unwrap_or_else(|e| e.into_inner()) = None;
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

    /// Claude's limits, with the weekly estimate when transcripts may be read.
    fn claude_limits(&self, now: u64) -> Option<claude_limits::Limits> {
        let mut kept = WEEKLY_NOW.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, limits)) = kept.as_ref() {
            if now.saturating_sub(*at) < ESTIMATE_KEEP_MS {
                return Some(limits.clone());
            }
        }
        let history = paths::claude_usage_history_files();
        let mut limits = claude_limits::latest(&paths::claude_limits_file(), &history, now)?;
        if let (true, Some(Some(model))) = (self.settings.session_details, WEEKLY.get()) {
            limits = limits.with_estimate(model, &history, &paths::claude_projects_dir(), now);
        }
        *kept = Some((now, limits.clone()));
        Some(limits)
    }

    fn panel_content(&self) -> Vec<(String, Ink)> {
        let (items, idle) = bubble::panel(&self.entries, &self.tracker, ESTIMATOR.get(), now_ms());
        let mut out = Vec::new();
        let now = now_ms();
        if self.settings.plan_limits {
            if let Some(limits) = self.claude_limits(now) {
                out.extend(limits.lines(now).into_iter().map(|l| (l, Ink::Dim)));
            }
        }
        if items.is_empty() {
            out.push(("All quiet".to_string(), Ink::Title));
        }
        let extra = items.len().saturating_sub(PANEL_MAX_ITEMS);
        for item in items.into_iter().take(PANEL_MAX_ITEMS) {
            let PanelItem { title, status, step, latest } = item;
            out.push((title, Ink::Title));
            out.push((status, Ink::Dim));
            if let Some(s) = step {
                out.push((s, Ink::Body));
            }
            if let Some(l) = latest {
                out.push((l, Ink::Body));
            }
        }
        if extra > 0 {
            out.push((format!("and {extra} more"), Ink::Dim));
        }
        match idle {
            0 => {}
            1 => out.push(("1 idle session".to_string(), Ink::Dim)),
            n => out.push((format!("{n} idle sessions"), Ink::Dim)),
        }
        out
    }

    /// Measure the text, size the panel to fit, and place it above the character.
    unsafe fn show_panel(&mut self) {
        let unit = |v: i32| v * self.dpi / 96;
        let (width, pad) = (unit(PANEL_WIDTH), unit(PANEL_PAD));
        let hdc = GetDC(self.panel);
        let mut y = pad;
        self.panel_lines.clear();
        for (text, ink) in self.panel_content() {
            if ink == Ink::Title && y > pad {
                y += unit(10);
            }
            let w: Vec<u16> = text.encode_utf16().collect();
            SelectObject(hdc, if ink == Ink::Title { self.title_font } else { self.body_font });
            let mut rect = RECT { left: pad, top: y, right: width - pad, bottom: y };
            DrawTextW(hdc, w.as_ptr() as _, w.len() as i32, &mut rect, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            rect.right = width - pad;
            y = rect.bottom + unit(3);
            self.panel_lines.push(PanelLine { text: w, ink, rect });
        }
        ReleaseDC(self.panel, hdc);
        let height = y + pad - unit(3);

        let mut r: RECT = zeroed();
        GetWindowRect(self.hwnd, &mut r);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        let work = info.rcWork;
        let anchor = if self.bubble.is_some() { r.top } else { r.top + 18 * self.scale as i32 };
        let mut py = anchor - height - unit(8);
        let mut px = (r.right - width).max(work.left);
        if py < work.top {
            py = work.top + unit(8);
            px = (r.left - width - unit(8)).max(work.left);
        }
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, unit(16), unit(16));
        SetWindowRgn(self.panel, region, 1);
        SetWindowPos(self.panel, HWND_TOPMOST, px, py, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(self.panel, null(), 1);
        self.panel_open = true;
    }

    unsafe fn hide_panel(&mut self) {
        if self.panel_open {
            ShowWindow(self.panel, SW_HIDE);
            self.panel_open = false;
            self.panel_lines.clear();
        }
    }

    unsafe fn stop_hover(&mut self) {
        self.hovering = false;
        KillTimer(self.hwnd, T_DWELL);
        self.hide_panel();
    }
}

unsafe fn make_icon(mood: Mood) -> HICON {
    const N: usize = 32;
    let mut c = Canvas::new();
    sprite::draw_portrait(&mut c);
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
        for y in N - 11..N {
            for x in N - 11..N {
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

/// A bug while handling one message must not take the character away. The panic hook has already
/// written what happened to `crash.log`, so drop the bubble in case it was the cause, and carry on.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match catch_unwind(AssertUnwindSafe(|| handle_message(hwnd, msg, wp, lp))) {
        Ok(result) => result,
        Err(_) => {
            let app = APP.load(Ordering::Relaxed);
            if !app.is_null() {
                (*app).bubble = None;
            }
            0
        }
    }
}

unsafe fn handle_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
        WM_NCMOUSEMOVE => {
            if !app.hovering {
                app.hovering = true;
                let mut t: TRACKMOUSEEVENT = zeroed();
                t.cbSize = size_of::<TRACKMOUSEEVENT>() as u32;
                t.dwFlags = TME_LEAVE | TME_NONCLIENT;
                t.hwndTrack = hwnd;
                TrackMouseEvent(&mut t);
                SetTimer(hwnd, T_DWELL, app.settings.hover_ms, None);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_NCMOUSELEAVE | WM_ENTERSIZEMOVE => app.stop_hover(),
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
            T_PROGRESS => app.tick(),
            T_DWELL => {
                KillTimer(hwnd, T_DWELL);
                app.tick();
                app.show_panel();
            }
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

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| paint_panel(hwnd, msg, wp, lp))).unwrap_or(0)
}

unsafe fn paint_panel(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = APP.load(Ordering::Relaxed);
    if msg != WM_PAINT || app.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let app = &*app;
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut client: RECT = zeroed();
    GetClientRect(hwnd, &mut client);
    let brush = CreateSolidBrush(PANEL_BG);
    FillRect(hdc, &client, brush);
    DeleteObject(brush);
    SetBkMode(hdc, TRANSPARENT as _);
    for line in &app.panel_lines {
        let (font, colour) = match line.ink {
            Ink::Title => (app.title_font, PANEL_TITLE),
            Ink::Body => (app.body_font, PANEL_TEXT),
            Ink::Dim => (app.body_font, PANEL_DIM),
        };
        SelectObject(hdc, font);
        SetTextColor(hdc, colour);
        let mut rect = line.rect;
        DrawTextW(hdc, line.text.as_ptr() as _, line.text.len() as i32, &mut rect, DT_WORDBREAK | DT_NOPREFIX);
    }
    EndPaint(hwnd, &ps);
    0
}

/// Sleeps in the kernel until the folder changes, then asks the window to rescan.
fn watch(dir: PathBuf, subtree: bool, hwnd: isize) {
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
                i32::from(subtree),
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

unsafe fn register_class(inst: HMODULE, name: &[u16], proc_: WNDPROC, cursor: bool) {
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = proc_;
    wc.hInstance = inst;
    wc.lpszClassName = name.as_ptr();
    if cursor {
        wc.hCursor = LoadCursorW(null_mut(), IDC_HAND);
    }
    RegisterClassW(&wc);
}

unsafe fn font(dpi: i32, points: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    CreateFontW(
        -(points * dpi / 72),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        0 as _,
        0 as _,
        0 as _,
        5 as _, // ClearType.
        0 as _,
        face.as_ptr(),
    )
}

/// Learn turn lengths without slowing anything down. Only timestamps are used.
fn load_history(hwnd: isize) {
    std::thread::spawn(move || {
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
        let cache = paths::data_dir().join("turn-history.json");
        let _ = ESTIMATOR.set(history::load(&paths::claude_projects_dir(), &cache));
        let _ = WEEKLY.set(claude_limits::learn_weekly(
            &paths::claude_limits_file(),
            &paths::claude_config_file(),
            &paths::claude_usage_history_files(),
            &paths::claude_projects_dir(),
        ));
        unsafe { PostMessageW(hwnd as HWND, WM_CHANGED, 0, 0) };
    });
}

/// Record panics, since a program with no console has nowhere else to say what went wrong.
fn log_panics(path: PathBuf) {
    set_hook(Box::new(move |info| {
        if CRASHES_LOGGED.fetch_add(1, Ordering::Relaxed) < MAX_CRASH_LINES {
            log_line(&path, &info.to_string().replace('\n', " "));
        }
    }));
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
    let agy_sessions = paths::antigravity_sessions_dir();
    let _ = fs::create_dir_all(&reports);
    let _ = fs::create_dir_all(&agy_sessions);
    log_panics(data.join("crash.log"));
    let settings = Settings::load();

    unsafe {
        let mutex_name = wide("Local\\CappyBuddy");
        let _instance = CreateMutexW(null(), 0, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return; // One capybara is plenty.
        }

        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(null());
        let class = wide("CappyBuddy");
        let panel_class = wide("CappyBuddyPanel");
        register_class(inst, &class, Some(wndproc), true);
        register_class(inst, &panel_class, Some(panel_proc), false);

        let dpi = GetDpiForSystem() as i32;
        let scale = ((dpi as usize * 5 / 2 + 48) / 96).max(2);
        let (width, height) = ((ART_W * scale) as i32, (ART_H * scale) as i32);
        let position_path = data.join("window-position.txt");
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
        // The panel ignores the mouse, so moving away from the character always closes it.
        let panel = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            panel_class.as_ptr(),
            panel_class.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        SetLayeredWindowAttributes(panel, 0, PANEL_ALPHA, LWA_ALPHA);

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
        let details = settings.session_details;
        let mut app = Box::new(App {
            hwnd,
            panel,
            log_path: data.join("activity.log"),
            position_path,
            projects: paths::claude_projects_dir(),
            settings,
            dpi,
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
            insights: Insights::new(),
            bubble: None,
            progress_timer: false,
            hovering: false,
            panel_open: false,
            panel_lines: Vec::new(),
            title_font: font(dpi, 10, 600),
            body_font: font(dpi, 10, 400),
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
        SetTimer(hwnd, T_FRAME, sprite::frame_ms((*ptr).mood), None);
        SetTimer(hwnd, T_LIVE, LIVENESS_MS, None);

        let handle = hwnd as isize;
        for (dir, subtree) in [
            (paths::claude_sessions_dir(), false),
            (reports, false),
            (agy_sessions, false),
            (paths::antigravity_brain_dir(), true),
        ] {
            std::thread::spawn(move || watch(dir, subtree, handle));
        }
        if details {
            load_history(handle);
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
