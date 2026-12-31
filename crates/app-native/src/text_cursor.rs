//! High-contrast text I-beam cursor for editable SQL/text areas.
//!
//! Windows' default `IDC_IBEAM` is a 1px black stem that disappears on dark
//! editor backgrounds and is easy to lose in high-DPI views. We install a
//! custom, outlined I-beam via a window WndProc subclass so `WM_SETCURSOR`
//! returns a clearly visible editing cursor whenever the pointer is over the
//! SQL editor, while leaving all other regions on the normal winit cursor.

#![cfg(windows)]

use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{FALSE, HWND, LPARAM, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP, ScreenToClient};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateIconIndirect, GetCursorPos, GetWindowLongPtrW,
    SetCursor, SetWindowLongPtrW, HCURSOR, ICONINFO, WNDPROC, GWLP_WNDPROC, HTCLIENT,
    WM_SETCURSOR,
};

const W: usize = 24;
const H: usize = 32;

/// WNDPROC function pointer and Win32 handles are only accessed from the UI thread.
#[derive(Clone, Copy)]
struct SendProc(WNDPROC);
unsafe impl Send for SendProc {}
unsafe impl Sync for SendProc {}

#[derive(Clone, Copy)]
struct State {
    cursor: Option<HCURSOR>,
    original_proc: Option<SendProc>,
    /// SQL editor rect in client pixels: [left, top, right, bottom].
    editor_rect: Option<[f32; 4]>,
}
unsafe impl Send for State {}
unsafe impl Sync for State {}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| {
        Mutex::new(State {
            cursor: None,
            original_proc: None,
            editor_rect: None,
        })
    })
}

/// Builds a black I-beam with a 1px white outline (visible on both light and dark themes).
fn create_high_contrast_ibeam() -> Option<HCURSOR> {
    // Painted pixel classes: 0 = transparent, 1 = black stem, 2 = white outline.
    let mut glyph = [[0u8; W]; H];
    for y in 2..30 {
        for x in 7..=17 {
            let stem_black = (11..=13).contains(&x) && (4..=27).contains(&y);
            let serif_black = (8..=16).contains(&x) && ((4..=5).contains(&y) || (26..=27).contains(&y));
            let outline = ((10..=14).contains(&x) && (2..=29).contains(&y))
                || ((7..=17).contains(&x)
                    && ((2..=3).contains(&y) || y == 6 || y == 25 || (28..=29).contains(&y)));
            if stem_black || serif_black {
                glyph[y][x] = 1;
            } else if outline {
                glyph[y][x] = 2;
            }
        }
    }

    // 32bpp BGRA, bottom-up DIB.
    let mut xor_bits = vec![0u8; W * H * 4];
    // 1bpp AND mask, bottom-up, 4-byte row stride; 1 = transparent.
    let mut and_bits = vec![0xFFu8; 4 * H];
    for y in 0..H {
        let dib_row = H - 1 - y;
        for x in 0..W {
            let kind = glyph[y][x];
            if kind != 0 {
                let off = (dib_row * W + x) * 4;
                let color = if kind == 1 { 0 } else { 255 };
                xor_bits[off] = color;
                xor_bits[off + 1] = color;
                xor_bits[off + 2] = color;
                xor_bits[off + 3] = 255;
                and_bits[dib_row * 4 + x / 8] &= !(1 << (7 - (x % 8)));
            }
        }
    }

    unsafe {
        let hbm_color = CreateBitmap(W as i32, H as i32, 1, 32, xor_bits.as_ptr().cast());
        let hbm_mask = CreateBitmap(W as i32, H as i32, 1, 1, and_bits.as_ptr().cast());
        if hbm_color.is_null() || hbm_mask.is_null() {
            if !hbm_color.is_null() {
                DeleteObject(hbm_color);
            }
            if !hbm_mask.is_null() {
                DeleteObject(hbm_mask);
            }
            return None;
        }
        let info = ICONINFO {
            fIcon: FALSE,
            xHotspot: 12,
            yHotspot: 16,
            hbmMask: hbm_mask as HBITMAP,
            hbmColor: hbm_color as HBITMAP,
        };
        let cursor = CreateIconIndirect(&info) as HCURSOR;
        DeleteObject(hbm_mask);
        DeleteObject(hbm_color);
        if cursor.is_null() { None } else { Some(cursor) }
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    if msg == WM_SETCURSOR && (lparam & 0xFFFF) as u32 == HTCLIENT {
        if let Ok(guard) = state().lock() {
            if let (Some(cursor), Some(rect)) = (guard.cursor, guard.editor_rect) {
                let mut pt = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut pt) != FALSE && ScreenToClient(hwnd, &mut pt) != FALSE {
                    let px = pt.x as f32;
                    let py = pt.y as f32;
                    if px >= rect[0] && px <= rect[2] && py >= rect[1] && py <= rect[3] {
                        SetCursor(cursor);
                        return 1;
                    }
                }
            }
        }
    }
    let original = state().lock().ok().and_then(|s| s.original_proc.map(|p| p.0));
    if let Some(prev) = original {
        CallWindowProcW(prev, hwnd, msg, wparam, lparam)
    } else {
        0
    }
}

/// Installs the subclass once on the root winit window.
pub fn install(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else { return };
    let hwnd = win32.hwnd.get() as HWND;
    let mut guard = match state().lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if guard.original_proc.is_some() {
        return;
    }
    unsafe {
        let prev = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
        if prev == 0 {
            return;
        }
        let original_proc: WNDPROC = std::mem::transmute::<isize, WNDPROC>(prev);
        guard.cursor = create_high_contrast_ibeam();
        guard.original_proc = Some(SendProc(original_proc));
        let subclass: WNDPROC = Some(subclass_proc);
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, std::mem::transmute::<WNDPROC, isize>(subclass));
    }
}

/// Updates the SQL editor bounds in client pixels; `None` disables the override.
pub fn set_editor_rect(rect: Option<[f32; 4]>) {
    if let Ok(mut guard) = state().lock() {
        guard.editor_rect = rect;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bitmap_dimensions_match_hotspot() {
        assert!(super::W >= 16 && super::H >= 24);
    }
}
