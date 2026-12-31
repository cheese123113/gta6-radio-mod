// The pictures of the menu and the pop-up on screen: always-on-top, click-through windows over the game's window
// (borderless mode) that never take focus or input. ../pengvin/src/overlay.rs draws and moves them; `Overlay` has
// the few functions of PengVIn's drawing surface that it uses.

use crate::overlay::{self, Canvases};
use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    HBITMAP, HDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic,
    IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// The game's main window: the one in front if it is this process's, else the largest visible top-level window of this process (not ours).
fn game_window(ours: &[HWND]) -> HWND {
    struct Find<'a> {
        pid: u32,
        ours: &'a [HWND],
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
struct Layer {
    hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    pixels: *mut u8,
    size: (i32, i32),
    shown: bool,
}

impl Layer {
    fn new(title: &str) -> Option<Layer> {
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
    fn resize(&mut self, w: i32, h: i32) -> bool {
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

    fn present(&mut self, x: i32, y: i32, alpha: u8) -> bool {
        let at = POINT { x, y };
        let size = SIZE { cx: self.size.0, cy: self.size.1 };
        let from = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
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
            DestroyWindow(self.hwnd);
            DeleteDC(self.dc);
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
        }
    }
}

/// A picture with its window: where it was last shown, and whether it was drawn this time.
struct Canvas {
    id: u32,
    layer: Layer,
    at: Option<(i32, i32, u8)>,
    drawn: bool,
}

/// What the drawing code shows its pictures with.
#[derive(Default)]
pub struct Overlay {
    pub width: f32,
    pub height: f32,
    corner: (i32, i32),
    canvases: RefCell<Vec<Canvas>>,
}

/// RGBA to the BGRA with the colours already times alpha that Windows wants.
pub fn to_windows(rgba: &[u8], out: &mut [u8]) {
    for (o, p) in out.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
        let a = u32::from(p[3]);
        let by = |v: u8| ((u32::from(v) * a + 127) / 255) as u8;
        o.copy_from_slice(&[by(p[2]), by(p[1]), by(p[0]), p[3]]);
    }
}

impl Overlay {
    pub fn canvas_create(&self, w: u32, h: u32) -> Option<u32> {
        let mut all = self.canvases.borrow_mut();
        let id = all.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let mut layer = Layer::new("Radio menu")?;
        if !layer.resize(w as i32, h as i32) {
            return None;
        }
        all.push(Canvas { id, layer, at: None, drawn: false });
        Some(id)
    }

    pub fn canvas_destroy(&self, id: u32) {
        self.canvases.borrow_mut().retain(|c| c.id != id);
    }

    pub fn canvas_update(&self, id: u32, rgba: &[u8], _stride: u32) -> bool {
        let mut all = self.canvases.borrow_mut();
        let Some(c) = all.iter_mut().find(|c| c.id == id) else { return false };
        let len = (c.layer.size.0 * c.layer.size.1 * 4) as usize;
        if rgba.len() != len || c.layer.pixels.is_null() {
            return false;
        }
        // SAFETY: the picture made by `resize` for this size.
        to_windows(rgba, unsafe { std::slice::from_raw_parts_mut(c.layer.pixels, len) });
        c.at = None;
        true
    }

    pub fn canvas_draw(&self, id: u32, x: f32, y: f32, _w: f32, _h: f32, tint: [f32; 4]) -> bool {
        let mut all = self.canvases.borrow_mut();
        let Some(c) = all.iter_mut().find(|c| c.id == id) else { return false };
        let at = (self.corner.0 + x as i32, self.corner.1 + y as i32, (tint[3].clamp(0.0, 1.0) * 255.0) as u8);
        if c.at != Some(at) {
            if !c.layer.present(at.0, at.1, at.2) {
                static TOLD: std::sync::Once = std::sync::Once::new();
                TOLD.call_once(|| crate::log("error: Windows did not show the menu's picture"));
                return false;
            }
            c.at = Some(at);
        }
        c.layer.show();
        c.drawn = true;
        true
    }

    /// Hides the pictures that were not drawn since the last time. Returns whether any is on screen.
    fn finish(&self) -> bool {
        let mut any = false;
        for c in self.canvases.borrow_mut().iter_mut() {
            if std::mem::take(&mut c.drawn) {
                any = true;
            } else {
                c.layer.hide();
            }
        }
        any
    }
}

/// Runs on its own thread for the life of the game.
pub fn run() {
    let mut o = Overlay::default();
    let mut shown = Canvases::default();
    let (mut game, mut looked) = (std::ptr::null_mut::<core::ffi::c_void>(), Instant::now() - Duration::from_secs(10));
    loop {
        let mut m: MSG = unsafe { std::mem::zeroed() };
        while unsafe { PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe { DispatchMessageW(&m) };
        }
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            let ours: Vec<HWND> = o.canvases.borrow().iter().map(|c| c.layer.hwnd).collect();
            game = game_window(&ours);
        }
        let front = !game.is_null() && unsafe { GetForegroundWindow() } == game && unsafe { IsIconic(game) } == 0;
        if front {
            let mut corner = POINT { x: 0, y: 0 };
            let mut r: RECT = unsafe { std::mem::zeroed() };
            unsafe {
                ClientToScreen(game, &mut corner);
                GetClientRect(game, &mut r);
            }
            (o.width, o.height, o.corner) = (r.right as f32, r.bottom as f32, (corner.x, corner.y));
            overlay::show(&o, &mut shown);
        }
        let any = o.finish();
        std::thread::sleep(Duration::from_millis(if any { 8 } else { 25 }));
    }
}
