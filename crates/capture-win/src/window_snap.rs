use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextW, IsIconic,
    IsWindowVisible, WS_EX_TOOLWINDOW,
};

use crate::{ScreenRect, ensure_per_monitor_dpi_aware};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowRect {
    pub hwnd: isize,
    pub title: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WindowRect {
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub const fn to_screen_rect(&self) -> ScreenRect {
        ScreenRect {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}

/// Enumerate top-level visible windows suitable for screenshot window snapping,
/// ordered topmost-first in Z-order. Filters out invisible, minimized, `WS_EX_TOOLWINDOW`,
/// and `DWMWA_CLOAKED` windows, and reads `DWMWA_EXTENDED_FRAME_BOUNDS`.
pub fn enumerate_snap_windows() -> Vec<WindowRect> {
    ensure_per_monitor_dpi_aware();
    let mut list: Vec<WindowRect> = Vec::new();
    let ptr = (&mut list as *mut Vec<WindowRect>) as isize;
    unsafe {
        let _ = EnumWindows(Some(enum_window_proc), LPARAM(ptr));
    }
    list
}

/// Find the topmost snap window under physical virtual-screen coordinates `(x, y)`.
pub fn find_window_at(x: i32, y: i32) -> Option<WindowRect> {
    let windows = enumerate_snap_windows();
    find_window_at_in(&windows, x, y).cloned()
}

/// Hit-test `(x, y)` against a pre-enumerated Z-ordered slice of snap windows.
pub fn find_window_at_in(windows: &[WindowRect], x: i32, y: i32) -> Option<&WindowRect> {
    windows.iter().find(|w| w.contains(x, y))
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<WindowRect>) };

    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }

    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }

    let mut cloaked: u32 = 0;
    let cloak_res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if cloak_res.is_ok() && cloaked != 0 {
        return BOOL(1);
    }

    let mut rect = RECT::default();
    let bounds_res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if bounds_res.is_err() && unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return BOOL(1);
    }

    if rect.right <= rect.left || rect.bottom <= rect.top {
        return BOOL(1);
    }

    let mut title_buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    let title = if len > 0 {
        String::from_utf16_lossy(&title_buf[..len as usize])
    } else {
        String::new()
    };

    list.push(WindowRect {
        hwnd: hwnd.0 as isize,
        title,
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    });

    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enumerate_snap_windows_valid_rects() {
        let windows = enumerate_snap_windows();
        for w in &windows {
            assert!(w.width() > 0, "window {:?} has non-positive width", w);
            assert!(w.height() > 0, "window {:?} has non-positive height", w);
            assert_ne!(w.hwnd, 0);
        }
    }

    #[test]
    fn test_find_window_at_in_z_order() {
        let windows = vec![
            WindowRect {
                hwnd: 1,
                title: "Top".into(),
                left: 10,
                top: 10,
                right: 100,
                bottom: 100,
            },
            WindowRect {
                hwnd: 2,
                title: "Bottom".into(),
                left: 0,
                top: 0,
                right: 200,
                bottom: 200,
            },
        ];
        assert_eq!(find_window_at_in(&windows, 50, 50).unwrap().hwnd, 1);
        assert_eq!(find_window_at_in(&windows, 150, 150).unwrap().hwnd, 2);
        assert!(find_window_at_in(&windows, 300, 300).is_none());
    }
}
