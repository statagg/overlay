use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClientRect, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TRANSPARENT,
};

#[derive(Clone, Copy, Debug)]
pub struct Hwnd(pub isize);

impl Hwnd {
    fn raw(self) -> HWND {
        self.0 as HWND
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub fn screen_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

pub fn apply_dwm(hwnd: Hwnd) {
    let (border, corners) = (DWMWA_COLOR_NONE, DWMWCP_DONOTROUND);
    unsafe {
        DwmSetWindowAttribute(
            hwnd.raw(),
            DWMWA_BORDER_COLOR as u32,
            (&raw const border).cast(),
            4,
        );
        DwmSetWindowAttribute(
            hwnd.raw(),
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corners).cast(),
            4,
        );
    }
}

pub fn set_cloaked(hwnd: Hwnd, cloaked: bool) {
    let value: i32 = cloaked.into();
    unsafe {
        DwmSetWindowAttribute(hwnd.raw(), DWMWA_CLOAK as u32, (&raw const value).cast(), 4)
    };
}

pub fn show(hwnd: Hwnd) {
    unsafe {
        ShowWindow(hwnd.raw(), SW_SHOWNOACTIVATE);
    }
    raise(hwnd);
}

pub fn raise(hwnd: Hwnd) {
    unsafe {
        SetWindowPos(
            hwnd.raw(),
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn place(hwnd: Hwnd, rect: PxRect) {
    unsafe {
        let mut outer = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut client = outer;
        GetWindowRect(hwnd.raw(), &mut outer);
        GetClientRect(hwnd.raw(), &mut client);
        let frame_w = (outer.right - outer.left) - (client.right - client.left);
        let frame_h = (outer.bottom - outer.top) - (client.bottom - client.top);
        SetWindowPos(
            hwnd.raw(),
            std::ptr::null_mut(),
            rect.x,
            rect.y,
            rect.w + frame_w,
            rect.h + frame_h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

pub fn outer_rect(hwnd: Hwnd) -> PxRect {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetWindowRect(hwnd.raw(), &mut r) };
    PxRect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    }
}

pub fn layer_whole_screen(hwnd: Hwnd, size: PxRect) {
    let (w, h) = screen_size();
    place(hwnd, PxRect { x: 0, y: 0, w, h });
    unsafe {
        let ex = GetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
        SetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
    }
    place(hwnd, size);
}

pub fn set_accepts_mouse(hwnd: Hwnd, accepts_mouse: bool) {
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE);
        let mut wanted = ex_style | WS_EX_NOACTIVATE as isize;
        if accepts_mouse {
            wanted &= !(WS_EX_TRANSPARENT as isize);
        } else {
            wanted |= WS_EX_TRANSPARENT as isize;
        }
        if wanted != ex_style {
            SetWindowLongPtrW(hwnd.raw(), GWL_EXSTYLE, wanted);
        }
    }
}
