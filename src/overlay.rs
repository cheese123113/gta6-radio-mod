// The menu and the now-playing pop-up on screen: two always-on-top, click-through windows over the game's
// window (borderless mode) that never take focus or input. The game side (radio.rs) fills VIEW; this
// thread moves the animated parts, draws with ui.rs and hands the finished picture to Windows.

use crate::ui::{self, Anim, Leaving, Painter, View};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    HBITMAP, HDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, IsWindowVisible, MSG,
    PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

pub static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// Nothing on screen any more (the menu code stopped).
pub fn hide() {
    if let Ok(mut v) = VIEW.lock() {
        *v = None;
    }
}

/// The game's main window: the one in front if it is this process's, else the largest visible top-level window of this process (not ours).
fn game_window(ours: [HWND; 2]) -> HWND {
    struct Find {
        pid: u32,
        ours: [HWND; 2],
        best: HWND,
        area: i64,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
        let f = unsafe { &mut *(l as *mut Find) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid == f.pid && !f.ours.contains(&h) && unsafe { IsWindowVisible(h) } != 0 {
            let mut r: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(h, &mut r) };
            let a = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
            if a > f.area {
                f.area = a;
                f.best = h;
            }
        }
        1
    }
    // not by size alone: VISE lays its own window over the whole game in this same process
    let front = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    if !front.is_null() && !ours.contains(&front) && unsafe { GetWindowThreadProcessId(front, &mut pid) } != 0 && pid == unsafe { GetCurrentProcessId() } {
        return front;
    }
    let mut f = Find { pid: unsafe { GetCurrentProcessId() }, ours, best: std::ptr::null_mut(), area: 0 };
    unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
    f.best
}

/// A window with its own picture.
pub struct Layer {
    pub hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    pub pixels: *mut u8,
    size: (i32, i32),
    shown: bool,
}

impl Layer {
    pub fn new(title: &str) -> Option<Layer> {
        let class = windows_sys::w!("RadioMenuPanel");
        let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
        let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hinst, lpszClassName: class, ..unsafe { std::mem::zeroed() } };
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let hwnd = unsafe {
            RegisterClassW(&wc);
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                8,
                8,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        Some(Layer { hwnd, dc: unsafe { CreateCompatibleDC(std::ptr::null_mut()) }, bmp: std::ptr::null_mut(), pixels: std::ptr::null_mut(), size: (0, 0), shown: false })
    }

    /// Makes the picture `w` x `h`. False if Windows has no memory for it.
    pub fn resize(&mut self, w: i32, h: i32) -> bool {
        if self.size == (w, h) && !self.pixels.is_null() {
            return true;
        }
        let mut bi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        let mut bits = std::ptr::null_mut();
        unsafe {
            let new = CreateDIBSection(self.dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if new.is_null() || bits.is_null() {
                return false;
            }
            SelectObject(self.dc, new);
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
            self.bmp = new;
        }
        self.pixels = bits.cast();
        self.size = (w, h);
        true
    }

    pub fn present(&mut self, x: i32, y: i32, alpha: f32) -> bool {
        let at = POINT { x, y };
        let size = SIZE { cx: self.size.0, cy: self.size.1 };
        let from = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe { UpdateLayeredWindow(self.hwnd, std::ptr::null_mut(), &at, &size, self.dc, &from, 0, &blend, ULW_ALPHA) != 0 }
    }

    fn show(&mut self) {
        if !self.shown {
            self.shown = true;
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
        }
    }

    fn hide(&mut self) {
        if self.shown {
            self.shown = false;
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
        }
    }
}

/// Moves `x` towards `to`; `speed` is how much of the way per second (about 3/speed s to arrive).
fn glide(x: &mut f32, to: f32, speed: f32, dt: f32) {
    *x += (to - *x) * (1.0 - (-speed * dt).exp());
    if (to - *x).abs() < 0.002 {
        *x = to;
    }
}

fn towards(x: f32, to: f32, step: f32) -> f32 {
    if x < to { (x + step).min(to) } else { (x - step).max(to) }
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The moving parts, one step at a time.
pub struct Motion {
    pub a: Anim,
    /// 0 closed .. 1 open
    pub open: f32,
    slide: f32,
    page: u64,
    last: Option<View>,
    notice: u64,
    notice_left: f32,
}

impl Default for Motion {
    fn default() -> Self {
        Motion { a: Anim::default(), open: 0.0, slide: 1.0, page: 0, last: None, notice: 0, notice_left: 0.0 }
    }
}

impl Motion {
    /// Returns true while something other than the equaliser is moving.
    pub fn step(&mut self, v: &View, dt: f32) -> bool {
        let a = &mut self.a;
        a.time += dt;
        let fresh = self.open <= 0.0;
        self.open = towards(self.open, f32::from(u8::from(v.open)), dt / if v.open { 0.24 } else { 0.16 });
        let (mark, scroll) = (v.selected as f32, ui::scroll_for(v.selected, v.rows.len()));
        let colour = ui::split(v.now.as_ref().map_or(v.accent, |n| n.accent));
        if fresh {
            // just opened: everything in place at once
            (a.mark, a.scroll, a.needle, a.accent) = (mark, scroll, v.dial_at as f32, colour);
            (self.slide, a.leaving, self.page) = (1.0, None, v.page);
            (self.notice_left, a.notice) = (0.0, 0.0);
            self.notice = v.notice.as_ref().map_or(self.notice, |n| n.0);
        } else if v.page != self.page {
            self.page = v.page;
            a.leaving = self.last.as_ref().map(|l| Leaving { title: l.title.clone(), sub: l.sub.clone(), rows: l.rows.clone(), playing: l.playing, scroll: a.scroll, mark: a.mark, accent: l.accent });
            a.forward = v.forward;
            (self.slide, a.mark, a.scroll) = (0.0, mark, scroll);
        }
        if self.slide < 1.0 {
            self.slide = (self.slide + dt / 0.26).min(1.0);
            if self.slide >= 1.0 {
                a.leaving = None;
            }
        }
        a.slide = ease(self.slide);
        // a jump from one end of a long list to the other starts close by
        let far = 11.0;
        if (mark - a.mark).abs() > far {
            a.mark = mark - far * (mark - a.mark).signum();
            a.scroll = a.scroll.clamp(scroll - far, scroll + far);
        }
        glide(&mut a.mark, mark, 24.0, dt);
        glide(&mut a.scroll, scroll, 18.0, dt);
        glide(&mut a.needle, v.dial_at as f32, 13.0, dt);
        for k in 0..3 {
            glide(&mut a.accent[k], colour[k], 6.0, dt);
        }
        if let Some((id, text)) = &v.notice
            && *id != self.notice
        {
            self.notice = *id;
            self.notice_left = 2.6;
            a.notice_text = text.clone();
        }
        self.notice_left = (self.notice_left - dt).max(0.0);
        a.notice = towards(a.notice, f32::from(u8::from(self.notice_left > 0.0)), dt / 0.16);
        let still = self.slide >= 1.0
            && self.open == f32::from(u8::from(v.open))
            && a.mark == mark
            && a.scroll == scroll
            && a.needle == v.dial_at as f32
            && (a.notice == 0.0 || a.notice == 1.0)
            && (0..3).all(|k| (a.accent[k] - colour[k]).abs() < 0.004);
        self.last = Some(v.clone());
        !still
    }
}

const POP_TIME: f32 = 4.6;

/// Runs on its own thread for the life of the game.
pub fn run() {
    if !ui::start() {
        return crate::log("error: GDI+ did not start; no menu can be drawn");
    }
    let (Some(paint), Some(mut menu), Some(mut pop)) = (Painter::new(), Layer::new("Radio menu"), Layer::new("Radio now playing")) else {
        return crate::log("error: could not create the menu window");
    };
    let ours = [menu.hwnd, pop.hwnd];
    let mut motion = Motion::default();
    // the last view while open, still shown while the menu slides out
    let mut open_view = View::default();
    let (mut game, mut looked) = (std::ptr::null_mut::<core::ffi::c_void>(), Instant::now() - Duration::from_secs(10));
    let mut before = Instant::now();
    let mut popup: Option<(ui::Now, f32)> = None;
    let mut popup_id = 0;
    let mut slowest = Duration::ZERO;
    let mut told = false;
    loop {
        let mut m: MSG = unsafe { std::mem::zeroed() };
        while unsafe { PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe { DispatchMessageW(&m) };
        }
        let now = Instant::now();
        let dt = (now - before).as_secs_f32().min(0.1);
        before = now;
        let mut v = VIEW.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
        // not over the pause menu
        v.open &= crate::swallow::mode_now() != 0;
        if let Some((id, song)) = &v.popup
            && *id != popup_id
        {
            popup_id = *id;
            popup = Some((song.clone(), 0.0));
        }
        if v.open {
            popup = None;
            open_view = v.clone();
        } else {
            open_view.open = false;
        }
        let wanted = v.open || motion.open > 0.0 || popup.is_some();
        if wanted && now - looked > Duration::from_secs(1) {
            looked = now;
            game = game_window(ours);
        }
        let fg = unsafe { GetForegroundWindow() };
        if !wanted || game.is_null() || fg != game || unsafe { IsIconic(game) } != 0 {
            menu.hide();
            pop.hide();
            motion.open = 0.0;
            if let Some((_, t)) = &mut popup {
                *t += dt;
                if *t > POP_TIME {
                    popup = None;
                }
            }
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        let mut corner = POINT { x: 0, y: 0 };
        let mut r: RECT = unsafe { std::mem::zeroed() };
        unsafe {
            ClientToScreen(game, &mut corner);
            GetClientRect(game, &mut r);
        }
        let (gw, gh) = (r.right as f32, r.bottom as f32);
        // whole menu always fits: 1080 lines = 1
        let s = (gh / 1080.0 * v.size).min(gh * 0.96 / ui::H).clamp(0.5, 3.0);
        let place = |w: i32, away: f32| -> f32 {
            let margin = gw * 0.035 - ui::EDGE * s;
            if v.right_side { gw - w as f32 - margin + away } else { margin - away }
        };
        let mut moving = false;
        if v.open || motion.open > 0.0 {
            moving |= motion.step(&open_view, dt);
        }
        if motion.open > 0.0 {
            let (w, h) = ui::menu_size(s);
            if menu.resize(w, h) {
                ui::draw_menu(&paint, menu.pixels, s, &open_view, &motion.a);
                let t = ease(motion.open);
                let x = place(w, (1.0 - t) * 36.0 * s);
                menu.present(corner.x + x as i32, corner.y + ((gh - h as f32) / 2.0) as i32, t);
                menu.show();
            }
        } else {
            menu.hide();
        }
        if let Some((song, t)) = &mut popup {
            *t += dt;
            let inn = ease(*t / 0.35);
            let out = ease((POP_TIME - *t) / 0.3);
            let k = inn.min(out);
            moving |= k < 1.0;
            let (w, h) = ui::popup_size(s);
            if pop.resize(w, h) {
                ui::draw_popup(&paint, pop.pixels, s, song, *t);
                let x = place(w, (1.0 - k) * 50.0 * s);
                pop.present(corner.x + x as i32, corner.y + (gh * 0.16) as i32, k);
                pop.show();
            }
            if *t >= POP_TIME {
                popup = None;
            }
        }
        if popup.is_none() {
            pop.hide();
        }
        let took = now.elapsed();
        slowest = slowest.max(took);
        if !told && motion.open >= 1.0 && !moving {
            told = true;
            crate::log(&format!("menu drawn at {:.0} % size for a {gw:.0}x{gh:.0} window, slowest picture {:.1} ms", s * 100.0, slowest.as_secs_f32() * 1000.0));
        }
        let frame = Duration::from_millis(if moving { 12 } else { 33 });
        std::thread::sleep(frame.saturating_sub(took).max(Duration::from_millis(2)));
    }
}
