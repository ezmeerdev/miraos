//! The Windows window: a per-pixel transparent, always-on-top tool window.

mod media;
mod surface;
mod text;

use crate::agents::{self, Agent, Session, State};
use crate::model::{Command, Snapshot, Track};
use crate::ui::{self, CANVAS_H, CANVAS_W, Frame, Hit, Island, Tab};
use std::cell::RefCell;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use surface::Surface;
use tiny_skia::Pixmap;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const TIMER: usize = 1;
const WM_APP_SHOW: u32 = WM_APP + 1;
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: PCWSTR = w!("MiraIsland");
const MENU_AUTOSTART: usize = 1;
const MENU_QUIT: usize = 2;
const MENU_CONNECT: usize = 3;
const MENU_DISCONNECT: usize = 4;

struct App {
    state: Arc<Mutex<Snapshot>>,
    commands: Sender<Command>,
    text: text::GdiText,
    surface: Surface,
    pixmap: Pixmap,
    scale: f32,
    origin: POINT,
    /// Animation progress, 0 = pill, 1 = card.
    open: f32,
    velocity: f32,
    dragging: Option<Hit>,
    /// Value shown until the player catches up with a click or drag.
    pending: Option<(Command, Instant)>,
    keep_open_until: Instant,
    hidden: bool,
    started: Instant,
    last_tick: Instant,
    last_drawn: String,
    interval: u32,
    ticks: u32,
    demo: bool,
    tab: Tab,
    sessions: Vec<Session>,
    sessions_read: Instant,
    /// Whether the card was closed on the last tick.
    was_closed: bool,
    draw_error: Option<String>,
    last_log: String,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app unless it is already borrowed by an outer message.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn fatal(message: &str) {
    let wide: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL terminated and outlives the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("Mira Island"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn run(demo: bool) -> windows::core::Result<()> {
    // SAFETY: plain Win32 setup on the main thread.
    unsafe {
        CreateMutexW(None, false, w!("Local\\MiraIslandSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Opening the app again shows where the running one is.
            if let Ok(other) = FindWindowW(w!("MiraIsland"), None) {
                PostMessageW(Some(other), WM_APP_SHOW, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("MiraIsland"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("Mira Island"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;

        let state = Arc::new(Mutex::new(Snapshot::default()));
        let (commands, receiver) = channel();
        if demo {
            *state.lock().unwrap() = demo_snapshot();
        } else {
            let state = state.clone();
            std::thread::spawn(move || media::run(state, receiver));
        }

        let now = Instant::now();
        let mut app = App {
            state,
            commands,
            text: text::GdiText::default(),
            surface: Surface::new(1, 1)?,
            pixmap: Pixmap::new(1, 1).expect("1x1 pixmap"),
            scale: 1.0,
            origin: POINT::default(),
            open: 0.0,
            velocity: 0.0,
            dragging: None,
            pending: None,
            keep_open_until: now,
            hidden: false,
            started: now,
            last_tick: now,
            last_drawn: String::new(),
            interval: 0,
            ticks: 0,
            demo,
            tab: Tab::default(),
            sessions: if demo { demo_sessions() } else { Vec::new() },
            sessions_read: now - Duration::from_secs(1),
            was_closed: true,
            draw_error: None,
            last_log: String::new(),
        };
        app.layout(hwnd, GetDpiForWindow(hwnd))?;
        app.tick(hwnd);
        APP.with(|a| *a.borrow_mut() = Some(app));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

/// Whether the window in front covers the whole primary screen. A maximised
/// window or the desktop itself does not count.
fn foreground_is_full_screen() -> bool {
    // SAFETY: the handle is only queried, and the buffers are sized by slices.
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() || IsZoomed(front).as_bool() {
            return false;
        }
        let mut name = [0u16; 32];
        let n = GetClassNameW(front, &mut name).max(0) as usize;
        let class = String::from_utf16_lossy(&name[..n]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "MiraIsland"
        ) {
            return false;
        }
        let mut r = RECT::default();
        GetWindowRect(front, &mut r).is_ok()
            && r.left <= 0
            && r.top <= 0
            && r.right >= GetSystemMetrics(SM_CXSCREEN)
            && r.bottom >= GetSystemMetrics(SM_CYSCREEN)
    }
}

fn demo_sessions() -> Vec<Session> {
    let make = |agent, state, project: &str, tool: &str| Session {
        agent,
        state,
        project: project.into(),
        tool: tool.into(),
        age: 2,
    };
    vec![
        make(Agent::Codex, State::Waiting, "billing-api", ""),
        make(Agent::Claude, State::Working, "miraos", "Bash"),
        make(Agent::Claude, State::Done, "website", ""),
        make(
            Agent::Antigravity,
            State::Working,
            "shop-app",
            "run_command",
        ),
    ]
}

fn demo_snapshot() -> Snapshot {
    let mut art = Pixmap::new(64, 64).expect("demo art");
    for (i, p) in art.pixels_mut().iter_mut().enumerate() {
        let y = (i / 64) as u8;
        *p = tiny_skia::ColorU8::from_rgba(230, 110 + y * 2, 150 - y, 255).premultiply();
    }
    Snapshot {
        track: Some(Track {
            title: "Morning Light".into(),
            artist: "Daybreak".into(),
            app: "Demo".into(),
            playing: true,
            position: 65.0,
            duration: 213.0,
            art: Some(Arc::new(art)),
        }),
        volume: Some(0.55),
        muted: false,
    }
}

impl App {
    /// Sizes the buffers for the DPI and centres the window on the primary screen.
    fn layout(&mut self, hwnd: HWND, dpi: u32) -> windows::core::Result<()> {
        self.scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let w = (CANVAS_W * self.scale).round() as i32;
        let h = (CANVAS_H * self.scale).round() as i32;
        self.surface = Surface::new(w, h)?;
        if let Some(pm) = Pixmap::new(w as u32, h as u32) {
            self.pixmap = pm;
        }
        self.text.reset();
        // SAFETY: valid window handle.
        unsafe {
            self.origin = POINT {
                x: (GetSystemMetrics(SM_CXSCREEN) - w) / 2,
                y: 0,
            };
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                self.origin.x,
                0,
                w,
                h,
                SWP_NOACTIVATE,
            )?;
        }
        self.last_drawn.clear();
        Ok(())
    }

    fn pointer(&self) -> (f32, f32) {
        let mut p = POINT::default();
        // SAFETY: `p` is a valid out pointer.
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        (
            (p.x - self.origin.x) as f32 / self.scale,
            (p.y - self.origin.y) as f32 / self.scale,
        )
    }

    fn snapshot(&mut self) -> Snapshot {
        let mut snap = self.state.lock().map(|s| s.clone()).unwrap_or_default();
        match self.pending {
            Some((c, until)) if Instant::now() < until => match (c, snap.track.as_mut()) {
                (Command::Seek(s), Some(t)) => t.position = s,
                (Command::Volume(v), _) => {
                    snap.volume = snap.volume.map(|_| v);
                    snap.muted = false;
                }
                _ => {}
            },
            _ => self.pending = None,
        }
        snap
    }

    fn send(&mut self, c: Command) {
        if matches!(c, Command::Seek(_) | Command::Volume(_)) {
            self.pending = Some((c, Instant::now() + Duration::from_millis(900)));
        }
        if self.demo {
            if let Ok(mut s) = self.state.lock() {
                apply_demo(&mut s, c);
            }
        } else {
            let _ = self.commands.send(c);
        }
    }

    fn apply_drag(&mut self, hit: Hit, finished: bool) {
        match hit {
            Hit::Volume(v) => self.send(Command::Volume(v)),
            Hit::Seek(f) => {
                if let Some(t) = self.snapshot().track {
                    let target = f64::from(f) * t.duration;
                    if finished {
                        self.send(Command::Seek(target));
                    } else {
                        // Preview only; players stutter if seeked continuously.
                        self.pending = Some((
                            Command::Seek(target),
                            Instant::now() + Duration::from_secs(60),
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    /// Writes what Windows thinks of our window, for "it does not show" reports.
    fn log(&mut self, hwnd: HWND, notifications: i32) {
        let mut r = RECT::default();
        // SAFETY: valid window handle and out pointer.
        let (visible, screen) = unsafe {
            let _ = GetWindowRect(hwnd, &mut r);
            let screen = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            (IsWindowVisible(hwnd).as_bool(), screen)
        };
        let line = format!(
            "visible={visible} hidden_for_full_screen={} notification_state={notifications} \
             window={},{},{},{} screen={}x{} scale={} draw_error={:?}\n",
            self.hidden,
            r.left,
            r.top,
            r.right,
            r.bottom,
            screen.0,
            screen.1,
            self.scale,
            self.draw_error,
        );
        if line != self.last_log
            && let Some(dir) = agents::status_dir().and_then(|d| Some(d.parent()?.to_path_buf()))
        {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("window.log"), &line);
            self.last_log = line;
        }
    }

    /// Advances the animation, redraws if anything visible changed and picks
    /// the next timer interval: fast only while something is moving.
    fn tick(&mut self, hwnd: HWND) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        self.ticks = self.ticks.wrapping_add(1);

        // Stay out of the way of full screen games, videos and presentations.
        if self.ticks.is_multiple_of(10) {
            // SAFETY: no preconditions.
            let notifications = unsafe { SHQueryUserNotificationState() }.map_or(0, |s| s.0);
            // QUNS_BUSY is not used: some PCs report it with nothing full screen.
            let full = notifications == QUNS_RUNNING_D3D_FULL_SCREEN.0
                || notifications == QUNS_PRESENTATION_MODE.0
                || foreground_is_full_screen();
            // SAFETY: valid window handle.
            unsafe {
                if full != self.hidden {
                    self.hidden = full;
                    self.last_drawn.clear();
                    let _ = ShowWindow(hwnd, if full { SW_HIDE } else { SW_SHOWNOACTIVATE });
                }
                if !full {
                    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                }
            }
            self.log(hwnd, notifications);
        }

        if !self.demo && now - self.sessions_read >= Duration::from_millis(400) {
            self.sessions_read = now;
            if let Some(dir) = agents::status_dir() {
                self.sessions = agents::load(&dir, SystemTime::now());
            }
        }

        let snap = self.snapshot();
        let (px, py) = self.pointer();
        let busy = snap.track.is_some() || ui::headline(&self.sessions).is_some();
        let over = Island::new(self.open, busy).contains(px, py);
        if over {
            self.keep_open_until = now + Duration::from_millis(250);
        }
        let target = if over || self.dragging.is_some() || now < self.keep_open_until {
            1.0
        } else {
            0.0
        };

        // Open on the agent that is waiting for an answer.
        if target > 0.0
            && self.was_closed
            && let Some(s) = self.sessions.iter().find(|s| s.state == State::Waiting)
        {
            self.tab = Tab::Agent(s.agent);
        }
        self.was_closed = target == 0.0;

        // Slightly under-damped spring.
        self.velocity += ((target - self.open) * 320.0 - self.velocity * 30.0) * dt;
        self.open += self.velocity * dt;
        let settled = (target - self.open).abs() < 0.002 && self.velocity.abs() < 0.02;
        if settled {
            self.open = target;
            self.velocity = 0.0;
        }
        self.open = self.open.clamp(0.0, 1.03);

        let playing = snap.track.as_ref().is_some_and(|t| t.playing);
        let interval = if !settled || self.dragging.is_some() {
            15
        } else if (playing || ui::headline(&self.sessions).is_some()) && !self.hidden {
            66
        } else {
            120
        };
        if interval != self.interval {
            self.interval = interval;
            // SAFETY: replaces the existing timer with the same id.
            unsafe {
                SetTimer(Some(hwnd), TIMER, interval, None);
            }
        }
        if !self.hidden {
            self.draw(hwnd, &snap);
        }
    }

    fn draw(&mut self, hwnd: HWND, snap: &Snapshot) {
        let time = self.started.elapsed().as_secs_f32();
        let clock = clock();
        let animating = ui::headline(&self.sessions).is_some()
            || (self.open > 0.0 && matches!(self.tab, Tab::Agent(_)));
        let agents = format!(
            "{:?}{:?}{:.1}",
            self.tab,
            self.sessions,
            if animating { time } else { 0.0 }
        );
        // Everything that can change a pixel.
        let key = match &snap.track {
            Some(t) => format!(
                "{:.3}|{}|{}|{}|{}|{:.0}|{:.0}|{}|{:?}|{}|{:.1}",
                self.open,
                t.title,
                t.artist,
                t.app,
                t.playing,
                t.position,
                t.duration,
                t.art.is_some(),
                snap.volume,
                snap.muted,
                if t.playing { time } else { 0.0 },
            ),
            None => format!("{:.3}|{clock}|{:?}|{}", self.open, snap.volume, snap.muted),
        };
        let key = key + &agents;
        if key == self.last_drawn {
            return;
        }
        self.last_drawn = key;

        let frame = Frame {
            snap,
            open: self.open,
            time,
            clock: &clock,
            tab: self.tab,
            sessions: &self.sessions,
        };
        ui::render(&mut self.pixmap, self.scale, &frame, &mut self.text);
        // tiny-skia is premultiplied RGBA, Windows wants premultiplied BGRA.
        for (dst, src) in self
            .surface
            .pixels()
            .iter_mut()
            .zip(self.pixmap.data().as_chunks::<4>().0)
        {
            *dst = u32::from_le_bytes([src[2], src[1], src[0], src[3]]);
        }
        let size = SIZE {
            cx: self.surface.width,
            cy: self.surface.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        // SAFETY: all pointers refer to locals that outlive the call. Fully
        // transparent pixels pass clicks through to the windows below.
        unsafe {
            let result = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&self.origin),
                Some(&size),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            // Try again on the next tick if Windows refused the picture.
            self.draw_error = result.err().map(|e| e.to_string());
            if self.draw_error.is_some() {
                self.last_drawn.clear();
            }
        }
    }
}

fn apply_demo(s: &mut Snapshot, c: Command) {
    match c {
        Command::PlayPause => {
            if let Some(t) = &mut s.track {
                t.playing = !t.playing;
            }
        }
        Command::Seek(p) => {
            if let Some(t) = &mut s.track {
                t.position = p;
            }
        }
        Command::Volume(v) => (s.volume, s.muted) = (Some(v), false),
        Command::ToggleMute => s.muted = !s.muted,
        Command::Previous | Command::Next => {}
    }
}

fn clock() -> String {
    let mut buf = [0u16; 32];
    // SAFETY: the buffer length is passed with the slice.
    let n = unsafe {
        GetTimeFormatEx(
            PCWSTR::null(),
            TIME_NOSECONDS,
            None,
            PCWSTR::null(),
            Some(&mut buf),
        )
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

fn autostart_enabled() -> bool {
    // SAFETY: only checks whether the value exists.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        ) == ERROR_SUCCESS
    }
}

fn set_autostart(on: bool) {
    // SAFETY: the value is a NUL terminated UTF-16 string with its byte length.
    unsafe {
        if !on {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
            return;
        }
        let mut path = [0u16; 1024];
        let n = GetModuleFileNameW(None, &mut path) as usize;
        if n == 0 || n >= path.len() {
            return;
        }
        let quoted: Vec<u16> = [u16::from(b'"')]
            .into_iter()
            .chain(path[..n].iter().copied())
            .chain([u16::from(b'"'), 0])
            .collect();
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            REG_SZ.0,
            Some(quoted.as_ptr().cast()),
            (quoted.len() * 2) as u32,
        );
    }
}

/// Copies the app somewhere stable, so the hooks keep working if the
/// download is moved or deleted.
fn installed_copy() -> std::io::Result<String> {
    let missing = || std::io::Error::other("LOCALAPPDATA is not set");
    let current = std::env::current_exe()?;
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(missing)?)
        .join("MiraIsland");
    let target = dir.join("mira-island.exe");
    if current != target {
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(&current, &target)?;
    }
    Ok(target.to_string_lossy().into_owned())
}

/// Edits the agents' hook settings. Only ever run from the menu.
fn connect_agents(on: bool) {
    let Some(home) = std::env::var_os("USERPROFILE") else {
        return;
    };
    let exe = match on.then(installed_copy).transpose() {
        Ok(exe) => exe,
        Err(e) => return fatal(&format!("Could not install a copy of Mira Island: {e}")),
    };
    let mut report = agents::connect(std::path::Path::new(&home), exe.as_deref());
    if on {
        report +=
            "\nStart a new session in each agent. Codex also asks you to trust the new hooks.";
    }
    let wide: Vec<u16> = report.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL terminated and outlives the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("Mira Island"),
            MB_OK | MB_TOPMOST,
        );
    }
}

/// Must be called without the app borrowed: the menu runs its own message loop.
fn show_menu(hwnd: HWND) {
    // SAFETY: the menu is created, shown and destroyed here.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let enabled = autostart_enabled();
        let check = if enabled { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(
            menu,
            MF_STRING | check,
            MENU_AUTOSTART,
            w!("Start with Windows"),
        );
        let _ = AppendMenuW(menu, MF_STRING, MENU_CONNECT, w!("Connect agents"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_DISCONNECT, w!("Disconnect agents"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit Mira Island"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Without this the menu does not close when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let choice = TrackPopupMenu(menu, flags, p.x, p.y, None, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        match choice {
            MENU_AUTOSTART => set_autostart(!enabled),
            MENU_CONNECT => connect_agents(true),
            MENU_DISCONNECT => connect_agents(false),
            MENU_QUIT => {
                let _ = DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let point = |scale: f32| {
        let x = f32::from(lparam.0 as u16 as i16) / scale;
        let y = f32::from((lparam.0 >> 16) as u16 as i16) / scale;
        (x, y)
    };
    match msg {
        WM_TIMER => {
            with_app(|a| a.tick(hwnd));
        }
        WM_APP_SHOW => {
            with_app(|a| {
                a.keep_open_until = Instant::now() + Duration::from_secs(5);
                a.tick(hwnd);
            });
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            let clicked = with_app(|a| {
                let snap = a.snapshot();
                let (x, y) = point(a.scale);
                if a.open < 0.9 {
                    return None;
                }
                let hit = ui::hit(x, y, &snap, a.tab)?;
                match hit {
                    Hit::PlayPause => a.send(Command::PlayPause),
                    Hit::Previous => a.send(Command::Previous),
                    Hit::Next => a.send(Command::Next),
                    Hit::Mute => a.send(Command::ToggleMute),
                    Hit::Seek(_) | Hit::Volume(_) => {
                        a.dragging = Some(hit);
                        a.apply_drag(hit, false);
                        // SAFETY: valid window handle.
                        unsafe {
                            SetCapture(hwnd);
                        }
                    }
                    Hit::Tab(t) => a.tab = t,
                    Hit::Output | Hit::Settings => {}
                }
                a.tick(hwnd);
                Some(hit)
            })
            .flatten();
            // These open other windows, so they run after the borrow ends.
            match clicked {
                // SAFETY: static strings.
                Some(Hit::Output) => unsafe {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        w!("ms-settings:sound"),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                },
                Some(Hit::Settings) => show_menu(hwnd),
                _ => {}
            }
        }
        WM_MOUSEMOVE => {
            with_app(|a| {
                if let Some(d) = a.dragging {
                    let hit = ui::drag(d, point(a.scale).0);
                    a.dragging = Some(hit);
                    a.apply_drag(hit, false);
                    a.tick(hwnd);
                }
            });
        }
        WM_LBUTTONUP => {
            with_app(|a| {
                if let Some(d) = a.dragging.take() {
                    a.apply_drag(ui::drag(d, point(a.scale).0), true);
                    // SAFETY: releasing our own capture.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            });
        }
        WM_RBUTTONUP => show_menu(hwnd),
        WM_DPICHANGED => {
            with_app(|a| a.layout(hwnd, u32::from(wparam.0 as u16)));
        }
        WM_DISPLAYCHANGE => {
            // SAFETY: valid window handle.
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            with_app(|a| a.layout(hwnd, dpi));
        }
        WM_DESTROY => {
            // SAFETY: ends the message loop.
            unsafe { PostQuitMessage(0) }
        }
        // SAFETY: forwarding the unchanged arguments.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}
