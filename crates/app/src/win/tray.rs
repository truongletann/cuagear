use std::ptr::null_mut;

use cuagear_core::alerts::AlertEvent;
use cuagear_core::tray_summary::{BatteryTier, TraySummary};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, GetDC, ReleaseDC,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    HICON, ICONINFO, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP,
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

pub fn format_badge_text(summary: &TraySummary) -> String {
    match summary.percent {
        Some(p) => format!("{:02}", p.min(99)),
        None => "--".to_string(),
    }
}

pub fn tier_color_rgb(tier: BatteryTier) -> (u8, u8, u8) {
    match tier {
        BatteryTier::Good => (34, 197, 94),    // #22C55E
        BatteryTier::Medium => (245, 158, 11), // #F59E0B
        BatteryTier::Low => (239, 68, 68),     // #EF4444
        BatteryTier::Idle => (115, 115, 115),  // #737373
    }
}

fn copy_wide_fixed<const N: usize>(dst: &mut [u16; N], s: &str) {
    dst.fill(0);
    for (i, u) in s.encode_utf16().take(N - 1).enumerate() {
        dst[i] = u;
    }
}

/// 5x7 crisp bitmap font cho '0'..'9' và '-' (mỗi dòng 5 bit MSB-first).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        _ => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
    }
}

fn render_badge_icon(summary: &TraySummary) -> Result<HICON, String> {
    const SIZE: i32 = 32;
    let mut pixels = vec![0u32; (SIZE * SIZE) as usize];
    let (r, g, b) = tier_color_rgb(summary.tier);
    let bg = (0xFFu32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    let fg = 0xFF_FFFFFFu32;
    let bolt = 0xFF_FDE047u32;

    // Nền bo góc 32x32 (bỏ 2px góc)
    for y in 2..30 {
        for x in 2..30 {
            let corner = !(5..27).contains(&x) && !(5..27).contains(&y);
            if !corner {
                pixels[(y * SIZE + x) as usize] = bg;
            }
        }
    }

    // Vẽ 2 ký tự scale 2x (mỗi glyph 10x14, tổng 22x14, căn giữa)
    let text = format_badge_text(summary);
    let chars: Vec<char> = text.chars().take(2).collect();
    let start_x = 5i32;
    let start_y = 9i32;
    for (ci, &ch) in chars.iter().enumerate() {
        let rows = glyph_5x7(ch);
        let ox = start_x + (ci as i32) * 12;
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits & (1 << (4 - rx))) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let px = ox + rx * 2 + dx;
                            let py = start_y + (ry as i32) * 2 + dy;
                            if (0..SIZE).contains(&px) && (0..SIZE).contains(&py) {
                                pixels[(py * SIZE + px) as usize] = fg;
                            }
                        }
                    }
                }
            }
        }
    }

    // Góc trên-phải có vạch tia sét vàng nhỏ khi đang sạc
    if summary.charging {
        const BOLT_PTS: &[(i32, i32)] = &[
            (25, 2), (24, 3), (23, 4), (24, 4), (25, 4), (26, 4),
            (25, 5), (24, 6), (23, 7),
        ];
        for &(x, y) in BOLT_PTS {
            pixels[(y * SIZE + x) as usize] = bolt;
            if x + 1 < SIZE {
                pixels[(y * SIZE + x + 1) as usize] = bolt;
            }
        }
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    // SAFETY: Tạo DIB 32-bit, sao chép pixel ARGB vào bộ đệm do GDI cấp, tạo HICON rồi hủy bitmap tạm.
    unsafe {
        let hdc = GetDC(None);
        let mut bits: *mut std::ffi::c_void = null_mut();
        let hbm_color = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("CreateDIBSection lỗi: {e}"))?;
        let _ = ReleaseDC(None, hdc);

        if bits.is_null() {
            let _ = DeleteObject(hbm_color.into());
            return Err("DIB bits null".into());
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());

        let mask_bytes = vec![0u8; ((SIZE * SIZE) / 8) as usize];
        let hbm_mask = CreateBitmap(SIZE, SIZE, 1, 1, Some(mask_bytes.as_ptr().cast()));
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

pub struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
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
        // SAFETY: nid.cbSize và hWnd hợp lệ.
        if unsafe { !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() } {
            // SAFETY: Hủy icon nếu thêm tray thất bại.
            unsafe {
                let _ = DestroyIcon(hicon);
            }
            return Err("Shell_NotifyIconW(NIM_ADD) thất bại".into());
        }
        Ok(Self { hwnd, hicon })
    }

    pub fn update(&mut self, summary: &TraySummary) {
        let Ok(new_icon) = render_badge_icon(summary) else {
            return;
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_TIP,
            hIcon: new_icon,
            ..Default::default()
        };
        copy_wide_fixed(&mut nid.szTip, &summary.tooltip);
        // SAFETY: Cập nhật icon + tooltip cho tray icon đã đăng ký.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            let _ = DestroyIcon(self.hicon);
        }
        self.hicon = new_icon;
    }

    pub fn show_alert(&self, event: &AlertEvent) {
        let (title, body, flags) = match event {
            AlertEvent::LowBattery {
                device_name,
                percent,
                ..
            } => (
                "Pin yếu — cuagear".to_string(),
                format!("{device_name} còn {percent}%. Hãy cắm sạc."),
                NIIF_WARNING,
            ),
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

pub fn show_context_menu_for(hwnd: HWND, hfp_guard: bool, autostart: bool) {
    // SAFETY: Tạo và hiện popup menu Win32 chuẩn, hủy ngay sau TrackPopupMenuEx.
    unsafe {
        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };
        let add = |id: usize, text: &str, checked: Option<bool>| {
            let w = wide(text);
            let mut flags = MF_STRING;
            if let Some(c) = checked {
                flags |= if c { MF_CHECKED } else { MF_UNCHECKED };
            }
            let _ = AppendMenuW(hmenu, flags, id, PCWSTR(w.as_ptr()));
        };
        add(IDM_REFRESH, "Làm mới ngay", None);
        add(IDM_HFP_GUARD, "Chặn Hands-Free (HFP Guard)", Some(hfp_guard));
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        add(IDM_OPEN_CONFIG, "Mở file config.toml", None);
        add(IDM_AUTOSTART, "Khởi động cùng Windows", Some(autostart));
        add(IDM_UPDATE, "Kiểm tra cập nhật", None);
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        add(IDM_EXIT, "Thoát cuagear", None);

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
        // SAFETY: Gỡ icon khỏi tray và giải phóng HICON khi thoát.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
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
        };
        assert_eq!(format_badge_text(&s100), "99");

        let s84 = TraySummary {
            percent: Some(84),
            charging: true,
            tier: BatteryTier::Good,
            tooltip: String::new(),
        };
        assert_eq!(format_badge_text(&s84), "84");

        let idle = TraySummary {
            percent: None,
            charging: false,
            tier: BatteryTier::Idle,
            tooltip: String::new(),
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
