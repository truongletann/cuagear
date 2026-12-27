use std::ptr::null_mut;

use cuagear_core::alerts::AlertEvent;
use cuagear_core::model::{BatteryDevice, PowerState};
use cuagear_core::tray_summary::{BatteryTier, TraySummary};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    HICON, ICONINFO, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    WM_APP,
};
use windows::core::PCWSTR;

use super::wide;

pub const WM_TRAY_ICON: u32 = WM_APP + 10;
pub const TRAY_ID: u32 = 1;

pub const IDM_REFRESH: usize = 1001;
pub const IDM_HFP_GUARD: usize = 1002;
pub const IDM_OPEN_CONFIG: usize = 1003;
pub const IDM_AUTOSTART: usize = 1004;
pub const IDM_UPDATE: usize = 1005;
pub const IDM_EXIT: usize = 1006;
pub const IDM_PIN_AUTO: usize = 1100;
pub const IDM_PIN_DEV_BASE: usize = 1101;

pub fn format_badge_text(summary: &TraySummary) -> String {
    match summary.percent {
        Some(p) => format!("{}", p.min(100)),
        None => "--".to_string(),
    }
}

pub fn tier_color_rgb(tier: BatteryTier) -> (u8, u8, u8) {
    match tier {
        BatteryTier::Good => (22, 163, 74),    // #16A34A emerald-600
        BatteryTier::Medium => (217, 119, 6),  // #D97706 amber-600
        BatteryTier::Low => (220, 38, 38),     // #DC2626 red-600
        BatteryTier::Idle => (115, 115, 115),  // #737373 neutral-500
    }
}

fn copy_wide_fixed<const N: usize>(dst: &mut [u16; N], s: &str) {
    dst.fill(0);
    for (i, u) in s.encode_utf16().take(N - 1).enumerate() {
        dst[i] = u;
    }
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// Vẽ icon tray 64x64 sắc nét bằng Direct2D + DirectWrite (bo tròn mượt, chống răng cưa chuẩn Win11).
fn render_badge_icon(summary: &TraySummary) -> Result<HICON, String> {
    const PX: i32 = 64;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: PX,
            biHeight: -PX,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    // SAFETY: Tạo 32-bit premultiplied BGRA DIB + memory DC, vẽ Direct2D/DirectWrite lên DC rồi chuyển thành HICON.
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let mut bits: *mut std::ffi::c_void = null_mut();
        let hbm_res = CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let _ = ReleaseDC(None, screen_dc);

        let hbm_color = match hbm_res {
            Ok(h) => h,
            Err(e) => {
                let _ = DeleteDC(mem_dc);
                return Err(format!("CreateDIBSection lỗi: {e}"));
            }
        };
        if bits.is_null() {
            let _ = DeleteObject(hbm_color.into());
            let _ = DeleteDC(mem_dc);
            return Err("DIB bits null".into());
        }
        std::ptr::write_bytes(bits.cast::<u8>(), 0, (PX * PX * 4) as usize);
        let old_bmp = SelectObject(mem_dc, hbm_color.into());

        draw_badge_d2d(mem_dc, PX, summary);

        SelectObject(mem_dc, old_bmp);
        let _ = DeleteDC(mem_dc);

        let mask_bytes = vec![0u8; ((PX * PX) / 8) as usize];
        let hbm_mask = CreateBitmap(PX, PX, 1, 1, Some(mask_bytes.as_ptr().cast()));
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&info);
        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());
        hicon.map_err(|e| format!("CreateIconIndirect lỗi: {e}"))
    }
}

unsafe fn draw_badge_d2d(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    px: i32,
    summary: &TraySummary,
) {
    // SAFETY: Caller truyền memory DC đang chọn 32-bit BGRA DIB hợp lệ trên luồng STA.
    unsafe {
        let Ok(d2d) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
        else {
            return;
        };
        let Ok(dwrite) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else {
            return;
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 192.0, // 2x DIP -> 32x32 DIP = 64x64 px
            dpiY: 192.0,
            ..Default::default()
        };
        let Ok(rt) = d2d.CreateDCRenderTarget(&props) else {
            return;
        };
        let rect = RECT {
            left: 0,
            top: 0,
            right: px,
            bottom: px,
        };
        if rt.BindDC(hdc, &rect).is_err() {
            return;
        }

        let (r, g, b) = match summary.tier {
            BatteryTier::Good => (21, 128, 61),    // #15803D deep emerald (high contrast >= 5:1)
            BatteryTier::Medium => (180, 83, 9),   // #B45309 deep amber (contrast >= 5:1)
            BatteryTier::Low => (220, 38, 38),     // #DC2626 crimson
            BatteryTier::Idle => (82, 82, 91),     // #52525B slate
        };

        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));

        if let (Ok(br_bg), Ok(br_border), Ok(br_fg), Ok(br_bolt)) = (
            rt.CreateSolidColorBrush(&rgba(r, g, b, 1.0), None),
            rt.CreateSolidColorBrush(&rgba(255, 255, 255, 0.28), None),
            rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None),
            rt.CreateSolidColorBrush(&rgba(253, 224, 71, 1.0), None),
        ) {
            let pill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.5,
                    top: 1.5,
                    right: 30.5,
                    bottom: 30.5,
                },
                radiusX: 7.5,
                radiusY: 7.5,
            };
            rt.FillRoundedRectangle(&pill, &br_bg);
            rt.DrawRoundedRectangle(&pill, &br_border, 1.0, None);

            let text = format_badge_text(summary);
            let font_size = if text.len() >= 3 { 12.0 } else { 15.5 };
            let font = wide("Segoe UI");
            let locale = wide("en-US");
            if let Ok(fmt) = dwrite.CreateTextFormat(
                PCWSTR(font.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                PCWSTR(locale.as_ptr()),
            ) {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let w: Vec<u16> = text.encode_utf16().collect();
                let y_shift = if summary.charging { -1.5 } else { -0.5 };
                rt.DrawText(
                    &w,
                    &fmt,
                    &D2D_RECT_F {
                        left: 1.0,
                        top: 1.0 + y_shift,
                        right: 31.0,
                        bottom: 31.0 + y_shift,
                    },
                    &br_fg,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );
            }

            // Vạch sạc màu vàng tinh tế dưới đáy pill khi đang sạc
            if summary.charging {
                let bar = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 8.0,
                        top: 25.5,
                        right: 24.0,
                        bottom: 28.0,
                    },
                    radiusX: 1.25,
                    radiusY: 1.25,
                };
                rt.FillRoundedRectangle(&bar, &br_bolt);
            }
        }

        let _ = rt.EndDraw(None, None);
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
    registered: bool,
    last_summary: Option<TraySummary>,
}

impl TrayIcon {
    pub fn create(hwnd: HWND, initial: &TraySummary) -> Result<Self, String> {
        let hicon = render_badge_icon(initial)?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: hicon,
            ..Default::default()
        };
        copy_wide_fixed(&mut nid.szTip, &initial.tooltip);
        // SAFETY: nid.cbSize và hWnd hợp lệ; nếu taskbar chưa dựng xong lúc đăng nhập, giữ app sống để retry.
        let registered = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        let last_summary = registered.then(|| initial.clone());
        Ok(Self {
            hwnd,
            hicon,
            registered,
            last_summary,
        })
    }

    pub fn is_registered(&self) -> bool {
        self.registered
    }

    pub fn update(&mut self, summary: &TraySummary) {
        if !self.registered {
            self.recreate(summary);
            return;
        }
        if self.last_summary.as_ref() == Some(summary) {
            return;
        }
        let Ok(new_icon) = render_badge_icon(summary) else {
            return;
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: new_icon,
            ..Default::default()
        };
        copy_wide_fixed(&mut nid.szTip, &summary.tooltip);
        // SAFETY: Cập nhật icon + tooltip; nếu icon bị mất do Explorer restart thì tự NIM_ADD lại.
        let ok = unsafe {
            let modified = Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
                || Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            let _ = DestroyIcon(self.hicon);
            modified
        };
        self.hicon = new_icon;
        self.registered = ok;
        self.last_summary = ok.then(|| summary.clone());
    }

    pub fn recreate(&mut self, summary: &TraySummary) -> bool {
        let Ok(new_icon) = render_badge_icon(summary) else {
            return false;
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: new_icon,
            ..Default::default()
        };
        copy_wide_fixed(&mut nid.szTip, &summary.tooltip);
        // SAFETY: Đăng ký lại tray icon khi taskbar sẵn sàng hoặc Explorer khởi động lại.
        let added = unsafe {
            let ok = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            let _ = DestroyIcon(self.hicon);
            ok
        };
        self.hicon = new_icon;
        self.registered = added;
        self.last_summary = added.then(|| summary.clone());
        added
    }

    pub fn show_alert(&self, event: &AlertEvent) {
        let (title, body, flags) = match event {
            AlertEvent::LowBattery {
                device_name,
                percent,
                threshold,
                critical,
                ..
            } => {
                if *critical {
                    (
                        "Pin sắp cạn! — cuagear".to_string(),
                        format!("{device_name} chỉ còn {percent}% (mốc {threshold}%). Hãy cắm sạc ngay!"),
                        NIIF_WARNING,
                    )
                } else {
                    (
                        "Pin yếu — cuagear".to_string(),
                        format!("{device_name} còn {percent}% (mốc {threshold}%). Hãy cắm sạc."),
                        NIIF_WARNING,
                    )
                }
            }
            AlertEvent::FullCharge { device_name, .. } => (
                "Đã sạc đầy 100% — cuagear".to_string(),
                format!("{device_name} đã đầy pin, có thể rút sạc."),
                NIIF_INFO,
            ),
        };
        self.show_info(&title, &body, flags == NIIF_WARNING);
    }

    pub fn show_info(&self, title: &str, body: &str, warning: bool) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: NIF_INFO,
            dwInfoFlags: if warning { NIIF_WARNING } else { NIIF_INFO },
            ..Default::default()
        };
        copy_wide_fixed(&mut nid.szInfoTitle, title);
        copy_wide_fixed(&mut nid.szInfo, body);
        // SAFETY: Gửi thông báo balloon/toast Windows qua Shell_NotifyIconW.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn anchor_rect(&self) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        };
        // SAFETY: Truy vấn tọa độ thực tế của icon trên taskbar.
        unsafe { Shell_NotifyIconGetRect(&id) }.ok()
    }
}

pub fn show_context_menu_for(
    hwnd: HWND,
    hfp_guard: bool,
    autostart: bool,
    devices: &[BatteryDevice],
    pinned_id: Option<&str>,
) {
    // SAFETY: Tạo và hiện popup menu Win32 chuẩn, hủy ngay sau TrackPopupMenuEx.
    unsafe {
        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };
        let add = |menu, id: usize, text: &str, checked: Option<bool>| {
            let w = wide(text);
            let mut flags = MF_STRING;
            if let Some(c) = checked {
                flags |= if c { MF_CHECKED } else { MF_UNCHECKED };
            }
            let _ = AppendMenuW(menu, flags, id, PCWSTR(w.as_ptr()));
        };

        // Submenu chọn thiết bị hiển thị pin lên khay hệ thống
        if let Ok(sub) = CreatePopupMenu() {
            add(sub, IDM_PIN_AUTO, "Tự động (pin thấp nhất)", Some(pinned_id.is_none()));
            for (idx, d) in devices
                .iter()
                .filter(|d| d.power != PowerState::Disconnected)
                .take(16)
                .enumerate()
            {
                let label = match d.percent {
                    Some(p) => format!("{} ({p}%)", d.name),
                    None => d.name.clone(),
                };
                add(
                    sub,
                    IDM_PIN_DEV_BASE + idx,
                    &label,
                    Some(pinned_id == Some(d.id.as_str())),
                );
            }
            let title = wide("Pin hiển thị trên khay");
            let _ = AppendMenuW(hmenu, MF_POPUP, sub.0 as usize, PCWSTR(title.as_ptr()));
        }

        add(hmenu, IDM_REFRESH, "Làm mới ngay", None);
        add(
            hmenu,
            IDM_HFP_GUARD,
            "Chặn Hands-Free (HFP Guard)",
            Some(hfp_guard),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        add(hmenu, IDM_OPEN_CONFIG, "Mở file config.toml", None);
        add(
            hmenu,
            IDM_AUTOSTART,
            "Khởi động cùng Windows",
            Some(autostart),
        );
        add(hmenu, IDM_UPDATE, "Kiểm tra cập nhật", None);
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        add(hmenu, IDM_EXIT, "Thoát cuagear", None);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenuEx(
            hmenu,
            (TPM_RIGHTBUTTON | TPM_RIGHTALIGN | TPM_BOTTOMALIGN).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = DestroyMenu(hmenu);
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        };
        // SAFETY: Gỡ icon khỏi tray (nếu đã gắn) và giải phóng HICON khi thoát.
        unsafe {
            if self.registered {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            let _ = DestroyIcon(self.hicon);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_badge_text_and_tier_colors() {
        let s100 = TraySummary {
            percent: Some(100),
            charging: false,
            tier: BatteryTier::Good,
            tooltip: String::new(),
            active_device_id: None,
        };
        assert_eq!(format_badge_text(&s100), "100");

        let s84 = TraySummary {
            percent: Some(84),
            charging: true,
            tier: BatteryTier::Good,
            tooltip: String::new(),
            active_device_id: None,
        };
        assert_eq!(format_badge_text(&s84), "84");

        let idle = TraySummary {
            percent: None,
            charging: false,
            tier: BatteryTier::Idle,
            tooltip: String::new(),
            active_device_id: None,
        };
        assert_eq!(format_badge_text(&idle), "--");

        let good = tier_color_rgb(BatteryTier::Good);
        let med = tier_color_rgb(BatteryTier::Medium);
        let low = tier_color_rgb(BatteryTier::Low);
        let gray = tier_color_rgb(BatteryTier::Idle);
        assert!(good.1 > good.0);
        assert!(med.0 > med.2 && med.1 > med.2);
        assert!(low.0 > low.1 && low.0 > low.2);
        assert_eq!(gray.0, gray.1);
        assert_eq!(gray.1, gray.2);
    }
}
