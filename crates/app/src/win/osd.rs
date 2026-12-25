use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RAWKEYBOARD, RID_INPUT,
    RIDEV_INPUTSINK, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, KillTimer, LWA_ALPHA, RegisterClassW, RI_KEY_BREAK,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_PAINT, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

use super::{is_dark_mode, wide};

const OSD_CLASS: &str = "CuagearOsdWnd";
const OSD_W_DIP: f32 = 128.0;
const OSD_H_DIP: f32 = 38.0;
const TIMER_HIDE_ID: usize = 1;
const HIDE_DELAY_MS: u32 = 1200;

const HDR_SIZE: usize = size_of::<RAWINPUTHEADER>();
const MIN_KB_SIZE: usize = HDR_SIZE + size_of::<RAWKEYBOARD>();

pub fn register_capslock_raw_input(hwnd: HWND) {
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x06,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    // SAFETY: Đăng ký Raw Input chỉ đọc phím CapsLock mà không cản trở hay hook hệ thống.
    unsafe {
        let _ = RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32);
    }
}

/// Kiểm tra buffer RAWINPUT bàn phím có phải sự kiện nhả phím CapsLock không (tránh OOB trên x64 40B).
pub fn is_capslock_keyup_buffer(buf: &[u8]) -> bool {
    if buf.len() < MIN_KB_SIZE {
        return false;
    }
    // SAFETY: buf.len() >= size_of::<RAWINPUTHEADER>() + size_of::<RAWKEYBOARD>();
    // đọc riêng từng struct bằng read_unaligned nên không bao giờ đọc vượt vùng nhớ (40B trên x64).
    let (hdr, kb) = unsafe {
        let hdr = std::ptr::read_unaligned(buf.as_ptr().cast::<RAWINPUTHEADER>());
        let kb = std::ptr::read_unaligned(buf.as_ptr().add(HDR_SIZE).cast::<RAWKEYBOARD>());
        (hdr, kb)
    };
    hdr.dwType == RIM_TYPEKEYBOARD.0
        && kb.VKey == VK_CAPITAL.0
        && (kb.Flags as u32 & RI_KEY_BREAK) != 0
}

pub fn handle_raw_input_capslock(lparam: LPARAM) -> Option<bool> {
    let mut size = 0u32;
    let hraw = HRAWINPUT(lparam.0 as *mut _);
    // SAFETY: Lần gọi 1 lấy kích thước bộ đệm RAWINPUT.
    unsafe {
        GetRawInputData(hraw, RID_INPUT, None, &mut size, HDR_SIZE as u32);
    }
    if (size as usize) < MIN_KB_SIZE || size > 1024 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: Bộ đệm đủ size byte; đọc RAWINPUT.
    let read = unsafe {
        GetRawInputData(
            hraw,
            RID_INPUT,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            HDR_SIZE as u32,
        )
    };
    if read == u32::MAX || (read as usize) < MIN_KB_SIZE {
        return None;
    }
    if !is_capslock_keyup_buffer(&buf[..read as usize]) {
        return None;
    }
    // SAFETY: Bit thấp nhất của GetKeyState(VK_CAPITAL) là trạng thái toggle CapsLock.
    let on = unsafe { (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0 };
    Some(on)
}

struct OsdInner {
    d2d: ID2D1Factory,
    fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    caps_on: bool,
}

impl OsdInner {
    fn new() -> Result<Self, String> {
        // SAFETY: Tạo Direct2D & DirectWrite factory.
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| format!("OSD D2D1CreateFactory lỗi: {e}"))?;
        // SAFETY: Tạo DirectWrite factory.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
            .map_err(|e| format!("OSD DWriteCreateFactory lỗi: {e}"))?;
        let font = wide("Segoe UI");
        let locale = wide("vi-VN");
        // SAFETY: Tạo font định dạng chữ OSD.
        let fmt = unsafe {
            dwrite.CreateTextFormat(
                PCWSTR(font.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                13.0,
                PCWSTR(locale.as_ptr()),
            )
        }
        .map_err(|e| format!("OSD CreateTextFormat lỗi: {e}"))?;
        // SAFETY: Căn giữa văn bản OSD.
        unsafe {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        Ok(Self {
            d2d,
            fmt,
            target: None,
            caps_on: false,
        })
    }

    fn paint(&mut self, hwnd: HWND) {
        // SAFETY: Lấy DPI cửa sổ và vẽ pill OSD trong BeginDraw/EndDraw.
        unsafe {
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let px_w = (OSD_W_DIP * scale).round() as u32;
            let px_h = (OSD_H_DIP * scale).round() as u32;

            let rt = match &self.target {
                Some(rt) => {
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: px_w.max(1),
                        height: px_h.max(1),
                    });
                    rt.clone()
                }
                None => {
                    let Ok(rt) = self.d2d.CreateHwndRenderTarget(
                        &D2D1_RENDER_TARGET_PROPERTIES::default(),
                        &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                            hwnd,
                            pixelSize: D2D_SIZE_U {
                                width: px_w.max(1),
                                height: px_h.max(1),
                            },
                            ..Default::default()
                        },
                    ) else {
                        return;
                    };
                    self.target = Some(rt.clone());
                    rt
                }
            };

            let dark = is_dark_mode();
            let bg = if dark {
                D2D1_COLOR_F { r: 0.11, g: 0.11, b: 0.12, a: 1.0 }
            } else {
                D2D1_COLOR_F { r: 0.97, g: 0.97, b: 0.98, a: 1.0 }
            };
            let fg = if dark {
                D2D1_COLOR_F { r: 0.96, g: 0.96, b: 0.97, a: 1.0 }
            } else {
                D2D1_COLOR_F { r: 0.10, g: 0.10, b: 0.12, a: 1.0 }
            };
            let dot = if self.caps_on {
                D2D1_COLOR_F { r: 0.13, g: 0.77, b: 0.37, a: 1.0 }
            } else {
                D2D1_COLOR_F { r: 0.55, g: 0.55, b: 0.58, a: 1.0 }
            };

            rt.SetDpi(dpi, dpi);
            rt.BeginDraw();
            rt.Clear(Some(&bg));

            if let (Ok(br_fg), Ok(br_dot)) = (
                rt.CreateSolidColorBrush(&fg, None),
                rt.CreateSolidColorBrush(&dot, None),
            ) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 15.0,
                            top: OSD_H_DIP / 2.0 - 5.0,
                            right: 25.0,
                            bottom: OSD_H_DIP / 2.0 + 5.0,
                        },
                        radiusX: 5.0,
                        radiusY: 5.0,
                    },
                    &br_dot,
                );
                let label = if self.caps_on { "CAPS ON" } else { "CAPS OFF" };
                let w: Vec<u16> = label.encode_utf16().collect();
                rt.DrawText(
                    &w,
                    &self.fmt,
                    &D2D_RECT_F {
                        left: 28.0,
                        top: 0.0,
                        right: OSD_W_DIP - 8.0,
                        bottom: OSD_H_DIP,
                    },
                    &br_fg,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );
            }

            if rt.EndDraw(None, None).is_err() {
                self.target = None;
            }
        }
    }
}

pub struct CapsOsd {
    hwnd: HWND,
    inner: Box<RefCell<OsdInner>>,
}

impl CapsOsd {
    pub fn create() -> Result<Self, String> {
        let inner = Box::new(RefCell::new(OsdInner::new()?));
        let cls = wide(OSD_CLASS);
        // SAFETY: Tạo cửa sổ OSD click-through, không cướp focus; lưu *const RefCell vào GWLP_USERDATA.
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW lỗi: {e}"))?;
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(osd_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                128,
                38,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW(osd) lỗi: {e}"))?;

            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corner).cast(),
                size_of_val(&corner) as u32,
            );
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                std::ptr::from_ref(&*inner) as isize,
            );
            hwnd
        };
        Ok(Self { hwnd, inner })
    }

    pub fn show(&self, caps_on: bool) {
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.caps_on = caps_on;
        }
        // SAFETY: Không giữ borrow RefCell khi gọi ShowWindow/SetWindowPos để tránh aliasing khi re-enter.
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let w = (OSD_W_DIP * scale).round() as i32;
            let h = (OSD_H_DIP * scale).round() as i32;
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let wa = mi.rcWork;
                let x = wa.left + (wa.right - wa.left - w) / 2;
                let y = wa.bottom - h - (48.0 * scale).round() as i32;
                let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = SetTimer(Some(self.hwnd), TIMER_HIDE_ID, HIDE_DELAY_MS, None);
        }
    }
}

impl Drop for CapsOsd {
    fn drop(&mut self) {
        // SAFETY: Xóa GWLP_USERDATA trước khi hủy cửa sổ OSD.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn osd_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Con trỏ RefCell<OsdInner> hợp lệ trong suốt vòng đời CapsOsd.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<OsdInner>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint đúng chuẩn Win32; dùng try_borrow_mut tránh aliasing UB.
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
                if let Ok(mut inner) = (*ptr).try_borrow_mut() {
                    inner.paint(hwnd);
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_HIDE_ID {
                // SAFETY: Dừng timer và ẩn OSD sau 1.2 giây mà không giữ borrow nào.
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_HIDE_ID);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_40_byte_x64_keyboard_raw_input_without_oob() {
        let mut buf = vec![0u8; MIN_KB_SIZE];
        let hdr = RAWINPUTHEADER {
            dwType: RIM_TYPEKEYBOARD.0,
            dwSize: MIN_KB_SIZE as u32,
            ..Default::default()
        };
        let kb = RAWKEYBOARD {
            VKey: VK_CAPITAL.0,
            Flags: RI_KEY_BREAK as u16,
            ..Default::default()
        };
        // SAFETY: Bộ đệm có kích thước chính xác MIN_KB_SIZE.
        unsafe {
            std::ptr::write_unaligned(buf.as_mut_ptr().cast::<RAWINPUTHEADER>(), hdr);
            std::ptr::write_unaligned(buf[HDR_SIZE..].as_mut_ptr().cast::<RAWKEYBOARD>(), kb);
        }
        assert!(is_capslock_keyup_buffer(&buf));
        assert!(!is_capslock_keyup_buffer(&buf[..HDR_SIZE]));
    }
}
