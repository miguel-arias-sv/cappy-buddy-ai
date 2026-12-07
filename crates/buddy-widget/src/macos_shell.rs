//! macOS shell: a transparent floating panel, a menu bar icon, a hover panel and a folder check.
//! No browser engine. The folder check is a cheap look at a few file times each second, until a
//! proper FSEvents watch replaces it.

use buddy_core::bubble::{self, Bubble, PanelItem};
use buddy_core::history::{self, Estimator};
use buddy_core::model::{active_count, eta_text};
use buddy_core::settings::Settings;
use buddy_core::sources::claude_limits;
use buddy_core::sources::claude_transcript::Insights;
use buddy_core::sources::claude_usage;
use buddy_core::sprite::{self, Canvas, ART_H, ART_W};
use buddy_core::track::{Alert, Tracker};
use buddy_core::{collect, now_ms, paths, Activity, Entry, Mood, NativeProbe};
use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::panic::{catch_unwind, set_hook, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;

const SCALE: f64 = 3.0;
const LIVENESS_S: f64 = 30.0;
/// Only runs while something is active.
const PROGRESS_S: f64 = 5.0;
const WATCH_S: f64 = 1.0;
const MAX_LOG_BYTES: u64 = 1_000_000;
const ESTIMATE_KEEP_MS: u64 = 30_000;
const MAX_CRASH_LINES: u32 = 20;

const PANEL_WIDTH: f64 = 360.0;
const PANEL_PAD: f64 = 14.0;
const PANEL_MAX_ITEMS: usize = 4;
const PANEL_ALPHA: f64 = 252.0 / 255.0;
const PANEL_BG: (f64, f64, f64) = (0x28 as f64, 0x24 as f64, 0x30 as f64);
const PANEL_TEXT: (f64, f64, f64) = (0xF4 as f64, 0xF0 as f64, 0xE8 as f64);
const PANEL_DIM: (f64, f64, f64) = (0xC0 as f64, 0xB8 as f64, 0xB0 as f64);
const PANEL_TITLE: (f64, f64, f64) = (0xFF as f64, 0xD0 as f64, 0x80 as f64);

static ESTIMATOR: OnceLock<Estimator> = OnceLock::new();
/// How local work moves Claude's weekly limit, learned once in the background.
static WEEKLY: OnceLock<Option<claude_usage::Model>> = OnceLock::new();
/// Set by the background history loader, picked up by the folder check on the main thread.
static HISTORY_READY: AtomicBool = AtomicBool::new(false);
static CRASHES_LOGGED: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Title,
    Body,
    Dim,
}

struct App {
    mtm: MainThreadMarker,
    window: Retained<NSPanel>,
    view: Retained<CappyView>,
    panel: Retained<NSPanel>,
    panel_box: Retained<NSBox>,
    panel_text: Retained<NSTextField>,
    status: Retained<NSStatusItem>,
    target: Retained<MenuTarget>,
    log_path: PathBuf,
    position_path: PathBuf,
    projects: PathBuf,
    settings: Settings,
    frame: u32,
    mood: Mood,
    forced: Option<Mood>,
    entries: Vec<Entry>,
    tracker: Tracker,
    insights: Insights,
    bubble: Option<Bubble>,
    frame_timer: Option<Retained<NSTimer>>,
    progress_timer: Option<Retained<NSTimer>>,
    dwell_timer: Option<Retained<NSTimer>>,
    hovering: bool,
    panel_open: bool,
    visible: bool,
    watched: u64,
    weekly_now: Option<(u64, claude_limits::Limits)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The latest frame, read by the view whenever AppKit asks it to draw.
    static PIXELS: RefCell<Vec<u32>> = RefCell::new(vec![0; ART_W * ART_H]);
}

/// Run `f` on the app unless it is already busy (a nested run loop, such as an open menu) or gone.
/// A bug while handling one event must not take the character away: the panic hook has already
/// written what happened to `crash.log`, so drop the bubble in case it was the cause, and carry on.
fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let Some(app) = slot.as_mut() else { return };
        if catch_unwind(AssertUnwindSafe(|| f(app))).is_err() {
            app.bubble = None;
        }
    });
}

fn log_line(path: &Path, line: &str) {
    if fs::metadata(path).map(|m| m.len() > MAX_LOG_BYTES).unwrap_or(false) {
        let _ = fs::rename(path, path.with_extension("old.log"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {line}", now_ms() / 1000);
    }
}

fn colour(rgb: (f64, f64, f64)) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(rgb.0 / 255.0, rgb.1 / 255.0, rgb.2 / 255.0, 1.0)
}

fn timer(seconds: f64, repeats: bool, f: impl Fn(&mut App) + 'static) -> Retained<NSTimer> {
    let block = RcBlock::new(move |_: NonNull<NSTimer>| with_app(&f));
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, repeats, &block) }
}

/// A bitmap from premultiplied 0xAARRGGBB pixels, the sprite's own format.
fn bitmap(px: &[u32], w: usize, h: usize) -> Option<Retained<NSBitmapImageRep>> {
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w as isize,
            h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat(0), // Premultiplied R, G, B, A bytes: the one layout every macOS reads alike.
            (w * 4) as isize,
            32,
        )
    }?;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(data, w * h * 4) };
    for (out, p) in dst.chunks_exact_mut(4).zip(px) {
        out.copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]);
    }
    Some(rep)
}

fn make_icon(mood: Mood) -> Option<Retained<NSImage>> {
    const N: usize = 32;
    let mut c = Canvas::new();
    sprite::draw_portrait(&mut c);
    let (cx, cy, side) = sprite::ICON_CROP;
    let mut px = vec![0u32; N * N];
    for y in 0..N {
        for x in 0..N {
            px[y * N + x] = c.px[(cy + y * side / N) * ART_W + cx + x * side / N];
        }
    }
    if let Some(dot) = sprite::mood_dot(mood) {
        for y in N - 11..N {
            for x in N - 11..N {
                px[y * N + x] = dot;
            }
        }
    }
    let rep = bitmap(&px, N, N)?;
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(18.0, 18.0));
    image.addRepresentation(&rep);
    Some(image)
}

define_class!(
    /// The character: draws the latest frame, drags the window, opens the panel and menu.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CappyBuddyView"]
    struct CappyView;

    impl CappyView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let rep = PIXELS.with(|p| bitmap(&p.borrow(), ART_W, ART_H));
            if let (Some(rep), Some(ctx)) = (rep, NSGraphicsContext::currentContext()) {
                ctx.setImageInterpolation(NSImageInterpolation::None);
                rep.drawInRect(self.bounds());
            }
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            with_app(|app| app.stop_hover());
            if let Some(w) = self.window() {
                w.performWindowDragWithEvent(event);
            }
            with_app(|app| app.save_position());
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            let mut menu = None;
            with_app(|app| {
                app.stop_hover();
                menu = Some(app.menu());
            });
            if let Some(menu) = menu {
                NSMenu::popUpContextMenu_withEvent_forView(&menu, event, self);
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            with_app(|app| app.start_hover());
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            with_app(|app| app.stop_hover());
        }
    }
);

define_class!(
    /// Receives menu choices.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CappyBuddyMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(toggle:))]
        fn toggle(&self, _sender: Option<&AnyObject>) {
            with_app(|app| app.toggle());
        }

        #[unsafe(method(details:))]
        fn details(&self, _sender: Option<&AnyObject>) {
            with_app(|app| {
                app.settings.session_details = !app.settings.session_details;
                app.settings.save();
                app.insights = Insights::new();
                app.scan();
                app.rebuild_status_menu();
            });
        }

        #[unsafe(method(limits:))]
        fn limits(&self, _sender: Option<&AnyObject>) {
            with_app(|app| {
                app.settings.plan_limits = !app.settings.plan_limits;
                app.settings.save();
                app.weekly_now = None;
                app.rebuild_status_menu();
            });
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            let mut mtm = None;
            with_app(|app| {
                app.save_position();
                mtm = Some(app.mtm);
            });
            if let Some(mtm) = mtm {
                NSApplication::sharedApplication(mtm).terminate(None);
            }
        }
    }
);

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
            notify(&self.log_path, &title, &body);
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
        if active != self.progress_timer.is_some() {
            match self.progress_timer.take() {
                Some(t) => t.invalidate(),
                None => self.progress_timer = Some(timer(PROGRESS_S, true, |app| app.tick())),
            }
        }
        if self.panel_open {
            self.show_panel();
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
        if changed && self.visible {
            self.frame = 0;
            self.start_frames();
        }
        if tray || changed {
            self.update_tray(changed);
        }
        self.render();
    }

    fn start_frames(&mut self) {
        if let Some(t) = self.frame_timer.take() {
            t.invalidate();
        }
        let secs = sprite::frame_ms(self.mood) as f64 / 1000.0;
        self.frame_timer = Some(timer(secs, true, |app| {
            app.frame = app.frame.wrapping_add(1);
            app.refresh(false);
        }));
    }

    fn update_tray(&mut self, new_icon: bool) {
        let Some(button) = self.status.button(self.mtm) else { return };
        if new_icon {
            if let Some(icon) = make_icon(self.mood) {
                button.setImage(Some(&icon));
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
        button.setToolTip(Some(&NSString::from_str(&tip)));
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
        PIXELS.with(|p| p.borrow_mut().copy_from_slice(&c.px));
        self.view.setNeedsDisplay(true);
    }

    fn toggle(&mut self) {
        self.visible = !self.visible;
        if self.visible {
            self.window.orderFrontRegardless();
            self.start_frames();
            self.render();
        } else {
            self.window.orderOut(None);
            if let Some(t) = self.frame_timer.take() {
                t.invalidate();
            }
            self.stop_hover();
        }
        self.rebuild_status_menu();
    }

    fn menu(&self) -> Retained<NSMenu> {
        let menu = NSMenu::new(self.mtm);
        let item = |title: &str, action, checked: Option<bool>| {
            let it = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(self.mtm),
                    &NSString::from_str(title),
                    Some(action),
                    &NSString::from_str(""),
                )
            };
            unsafe { it.setTarget(Some(&self.target)) };
            if let Some(on) = checked {
                it.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            }
            menu.addItem(&it);
        };
        item(if self.visible { "Hide" } else { "Show" }, sel!(toggle:), None);
        item("Read session details", sel!(details:), Some(self.settings.session_details));
        item("Show Claude limits", sel!(limits:), Some(self.settings.plan_limits));
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        item("Quit", sel!(quit:), None);
        menu
    }

    fn rebuild_status_menu(&self) {
        self.status.setMenu(Some(&self.menu()));
    }

    fn save_position(&self) {
        let f = self.window.frame();
        let _ = fs::write(&self.position_path, format!("{} {}", f.origin.x as i64, f.origin.y as i64));
    }

    /// Claude's limits, with the weekly estimate when transcripts may be read.
    fn claude_limits(&mut self, now: u64) -> Option<claude_limits::Limits> {
        if let Some((at, limits)) = &self.weekly_now {
            if now.saturating_sub(*at) < ESTIMATE_KEEP_MS {
                return Some(limits.clone());
            }
        }
        let history = paths::claude_usage_history_files();
        let mut limits = claude_limits::latest(&paths::claude_limits_file(), &history, now)?;
        if let (true, Some(Some(model))) = (self.settings.session_details, WEEKLY.get()) {
            limits = limits.with_estimate(model, &history, &paths::claude_projects_dir(), now);
        }
        self.weekly_now = Some((now, limits.clone()));
        Some(limits)
    }

    fn panel_content(&mut self) -> Vec<(String, Ink)> {
        let now = now_ms();
        let (items, idle) = bubble::panel(&self.entries, &self.tracker, ESTIMATOR.get(), now);
        let mut out = Vec::new();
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

    /// Lay out the text, size the panel to fit, and place it above the character.
    fn show_panel(&mut self) {
        let lines = self.panel_content();
        let text: String = lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n");
        let attr = NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &NSString::from_str(&text));
        let title_font = NSFont::systemFontOfSize_weight(13.0, unsafe { NSFontWeightSemibold });
        let body_font = NSFont::systemFontOfSize(13.0);
        let mut at = 0usize;
        for (i, (line, ink)) in lines.iter().enumerate() {
            let len = line.encode_utf16().count() + usize::from(i + 1 < lines.len());
            let range = NSRange::new(at, len);
            let (font, rgb) = match ink {
                Ink::Title => (&title_font, PANEL_TITLE),
                Ink::Body => (&body_font, PANEL_TEXT),
                Ink::Dim => (&body_font, PANEL_DIM),
            };
            let style = NSMutableParagraphStyle::new();
            style.setParagraphSpacing(3.0);
            if *ink == Ink::Title && i > 0 {
                style.setParagraphSpacingBefore(10.0);
            }
            unsafe {
                attr.addAttribute_value_range(NSFontAttributeName, font, range);
                attr.addAttribute_value_range(NSForegroundColorAttributeName, &colour(rgb), range);
                attr.addAttribute_value_range(NSParagraphStyleAttributeName, &style, range);
            }
            at += len;
        }
        self.panel_text.setAttributedStringValue(&attr);
        let inner = PANEL_WIDTH - 2.0 * PANEL_PAD;
        self.panel_text.setPreferredMaxLayoutWidth(inner);
        let fit = self.panel_text.sizeThatFits(NSSize::new(inner, 10_000.0));
        let height = fit.height.ceil() + 2.0 * PANEL_PAD;
        self.panel_text.setFrame(NSRect::new(NSPoint::new(PANEL_PAD, PANEL_PAD), NSSize::new(inner, fit.height.ceil())));
        self.panel_box.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(PANEL_WIDTH, height)));

        // AppKit counts up from the bottom of the screen.
        let r = self.window.frame();
        let work = self.window.screen().map(|s| s.visibleFrame()).unwrap_or(r);
        let top = r.origin.y + r.size.height;
        let anchor = if self.bubble.is_some() { top } else { top - 18.0 * SCALE };
        let mut py = anchor + 8.0;
        let mut px = (r.origin.x + r.size.width - PANEL_WIDTH).max(work.origin.x);
        if py + height > work.origin.y + work.size.height {
            py = work.origin.y + work.size.height - height - 8.0;
            px = (r.origin.x - PANEL_WIDTH - 8.0).max(work.origin.x);
        }
        self.panel.setFrame_display(NSRect::new(NSPoint::new(px, py), NSSize::new(PANEL_WIDTH, height)), true);
        self.panel.orderFrontRegardless();
        self.panel_open = true;
    }

    fn hide_panel(&mut self) {
        if self.panel_open {
            self.panel.orderOut(None);
            self.panel_open = false;
        }
    }

    fn start_hover(&mut self) {
        if self.hovering {
            return;
        }
        self.hovering = true;
        let secs = self.settings.hover_ms as f64 / 1000.0;
        self.dwell_timer = Some(timer(secs, false, |app| {
            app.dwell_timer = None;
            if app.hovering {
                app.tick();
                app.show_panel();
            }
        }));
    }

    fn stop_hover(&mut self) {
        self.hovering = false;
        if let Some(t) = self.dwell_timer.take() {
            t.invalidate();
        }
        self.hide_panel();
    }

    /// Rescan when any watched folder changed, by names, sizes and modification times.
    fn check_folders(&mut self) {
        let sig = folder_signature();
        let history = HISTORY_READY.swap(false, Ordering::Relaxed);
        if sig != self.watched || history {
            self.watched = sig;
            self.scan();
        }
    }
}

fn folder_signature() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for dir in [
        paths::claude_sessions_dir(),
        paths::reports_dir(),
        paths::antigravity_sessions_dir(),
        paths::antigravity_brain_dir(),
    ] {
        dir.hash(&mut h);
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name();
            if name.to_string_lossy().ends_with(".key") {
                continue; // Never touch Claude's key files, not even their size.
            }
            name.hash(&mut h);
            if let Ok(m) = e.metadata() {
                m.len().hash(&mut h);
                m.modified().ok().hash(&mut h);
            }
        }
    }
    h.finish()
}

/// A notification through the system's own script runner, until the app ships as a signed bundle.
/// The text goes in as arguments, never as script.
/// Logs the title and whether the script runner accepted it, never the body.
fn notify(log: &Path, title: &str, body: &str) {
    let child = Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)"])
        .args(["-e", "end run", "--", title, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let (log, title) = (log.to_path_buf(), title.to_string());
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let result = child.wait().map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                log_line(&log, &format!("alert \"{title}\" sent, osascript {result}"));
            });
        }
        Err(e) => log_line(&log, &format!("alert \"{title}\" not sent: {e}")),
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

fn start_position(path: &Path, size: NSSize, mtm: MainThreadMarker) -> NSPoint {
    let saved = fs::read_to_string(path).ok().and_then(|s| {
        let mut it = s.split_whitespace().map(|v| v.parse::<f64>().ok());
        Some((it.next()??, it.next()??))
    });
    let screens = NSScreen::screens(mtm);
    if let Some((x, y)) = saved {
        let (cx, cy) = (x + size.width / 2.0, y + size.height / 2.0);
        let on_screen = screens.iter().any(|s| {
            let f = s.frame();
            cx >= f.origin.x && cx < f.origin.x + f.size.width && cy >= f.origin.y && cy < f.origin.y + f.size.height
        });
        if on_screen {
            return NSPoint::new(x, y);
        }
    }
    let wa = NSScreen::mainScreen(mtm).map(|s| s.visibleFrame()).unwrap_or(NSRect::ZERO);
    NSPoint::new(wa.origin.x + wa.size.width - size.width - 24.0, wa.origin.y + 24.0)
}

/// Learn turn lengths without slowing anything down. Only timestamps are used.
fn load_history() {
    std::thread::spawn(|| {
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0) };
        let cache = paths::data_dir().join("turn-history.json");
        let _ = ESTIMATOR.set(history::load(&paths::claude_projects_dir(), &cache));
        let _ = WEEKLY.set(claude_limits::learn_weekly(
            &paths::claude_limits_file(),
            &paths::claude_config_file(),
            &paths::claude_usage_history_files(),
            &paths::claude_projects_dir(),
        ));
        HISTORY_READY.store(true, Ordering::Relaxed);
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

/// One capybara is plenty: hold a lock on a file in the data folder for as long as this runs.
fn only_instance(data: &Path) -> bool {
    use std::os::fd::IntoRawFd;
    let Ok(f) = OpenOptions::new().create(true).truncate(false).write(true).open(data.join("widget.lock")) else {
        return true;
    };
    let fd = f.into_raw_fd(); // Kept open until the process ends.
    unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn borderless_panel(mtm: MainThreadMarker, rect: NSRect) -> Retained<NSPanel> {
    let mask = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let p: Retained<NSPanel> = unsafe {
        msg_send![NSPanel::alloc(mtm), initWithContentRect: rect, styleMask: mask, backing: NSBackingStoreType::Buffered, defer: false]
    };
    unsafe { p.setReleasedWhenClosed(false) };
    p.setOpaque(false);
    p.setBackgroundColor(Some(&NSColor::clearColor()));
    p.setHasShadow(false);
    p.setHidesOnDeactivate(false);
    p.setFloatingPanel(true);
    p.setLevel(NSFloatingWindowLevel);
    p.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    p
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let forced = args
        .iter()
        .position(|a| a == "--mood")
        .and_then(|i| args.get(i + 1))
        .and_then(|m| parse_mood(m));
    let data = paths::data_dir();
    let _ = fs::create_dir_all(paths::reports_dir());
    let _ = fs::create_dir_all(paths::antigravity_sessions_dir());
    if !only_instance(&data) {
        return;
    }
    log_panics(data.join("crash.log"));
    let settings = Settings::load();
    let details = settings.session_details;

    let mtm = MainThreadMarker::new().expect("the widget starts on the main thread");
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory); // No Dock icon.

    let size = NSSize::new(ART_W as f64 * SCALE, ART_H as f64 * SCALE);
    let position_path = data.join("window-position.txt");
    let origin = start_position(&position_path, size, mtm);
    let window = borderless_panel(mtm, NSRect::new(origin, size));
    let view: Retained<CappyView> =
        unsafe { msg_send![CappyView::alloc(mtm), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), size)] };
    let options = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(&view), None)
    };
    view.addTrackingArea(&area);
    window.setContentView(Some(&view));

    // The panel ignores the mouse, so moving away from the character always closes it.
    let panel = borderless_panel(mtm, NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(PANEL_WIDTH, 100.0)));
    panel.setIgnoresMouseEvents(true);
    panel.setAlphaValue(PANEL_ALPHA);
    panel.setLevel(NSFloatingWindowLevel + 1);
    let panel_box = NSBox::new(mtm);
    panel_box.setBoxType(NSBoxType::Custom);
    panel_box.setBorderWidth(0.0);
    panel_box.setCornerRadius(8.0);
    panel_box.setFillColor(&colour(PANEL_BG));
    panel_box.setContentViewMargins(NSSize::new(0.0, 0.0));
    panel_box.setTitlePosition(NSTitlePosition::NoTitle);
    let panel_text = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
    panel_text.setDrawsBackground(false);
    if let Some(content) = panel_box.contentView() {
        content.addSubview(&panel_text);
    }
    panel.setContentView(Some(&panel_box));

    let status = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let target: Retained<MenuTarget> = unsafe { msg_send![MenuTarget::alloc(mtm), init] };
    let mood = forced.unwrap_or(Mood::Sleep);

    let app = App {
        mtm,
        window,
        view,
        panel,
        panel_box,
        panel_text,
        status,
        target,
        log_path: data.join("activity.log"),
        position_path,
        projects: paths::claude_projects_dir(),
        settings,
        frame: 0,
        mood,
        forced,
        entries: Vec::new(),
        tracker: Tracker::new(),
        insights: Insights::new(),
        bubble: None,
        frame_timer: None,
        progress_timer: None,
        dwell_timer: None,
        hovering: false,
        panel_open: false,
        visible: true,
        watched: folder_signature(),
        weekly_now: None,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    with_app(|app| {
        app.update_tray(true);
        app.rebuild_status_menu();
        app.window.orderFrontRegardless();
        app.scan();
        app.start_frames();
    });
    let _live = timer(LIVENESS_S, true, |app| app.scan());
    let _watch = timer(WATCH_S, true, |app| app.check_folders());
    if details {
        load_history();
    }
    log_line(&data.join("activity.log"), "widget started (macOS)");
    ns_app.run();
}
