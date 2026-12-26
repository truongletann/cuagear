use std::cell::RefCell;
use std::sync::Arc;

use cuagear_core::model::{AudioEndpoint, BatteryDevice, PowerState};
use cuagear_core::tray_summary::BatteryTier;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, IDC_ARROW, IsWindowVisible, LoadCursorW, RegisterClassW,
    SW_HIDE, SW_SHOW, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;

use super::{is_dark_mode, wide};
use crate::state::{AppController, AppSnapshot, WorkerCmd};

const POPUP_CLASS: &str = "CuagearPopupWnd";
pub const POPUP_WIDTH_DIP: f32 = 344.0;
const MAX_HEIGHT_DIP: f32 = 420.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupAction {
    ToggleBtRadio,
    Refresh,
    SetG703Dpi(u16),
    ToggleBtDevice {
        address: u64,
        name: String,
        connect: bool,
    },
    SetAudioOutput(String),
    SetAudioInput(String),
    ToggleHfpGuard,
}

#[derive(Debug, Clone)]
pub struct HitRegion {
    pub rect: (f32, f32, f32, f32),
    pub action: PopupAction,
    pub label: String,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct DeviceRowLayout {
    pub y: f32,
    pub device: BatteryDevice,
    pub has_disconnect_btn: bool,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub height: f32,
    pub hits: Vec<HitRegion>,
    pub device_rows: Vec<DeviceRowLayout>,
    pub audio_divider_y: f32,
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && haystack.to_lowercase().contains(&needle.to_lowercase())
}

pub fn compute_popup_origin(anchor: Option<RECT>, wa: RECT, w: i32, h: i32) -> (i32, i32) {
    match anchor {
        Some(r) => {
            let cx = (r.left + r.right) / 2;
            let x = (cx - w / 2).clamp(wa.left + 8, (wa.right - w - 8).max(wa.left + 8));
            let y = (r.top - h - 10).clamp(wa.top + 8, (wa.bottom - h - 8).max(wa.top + 8));
            (x, y)
        }
        None => (
            (wa.right - w - 12).max(wa.left + 8),
            (wa.bottom - h - 12).max(wa.top + 8),
        ),
    }
}

pub fn compute_layout(snapshot: &AppSnapshot, width: f32) -> Layout {
    let pad = 14.0f32;
    let mut hits = Vec::new();
    let mut device_rows = Vec::new();

    // Header (y: 10..42)
    hits.push(HitRegion {
        rect: (width - pad - 108.0, 12.0, width - pad - 34.0, 36.0),
        action: PopupAction::ToggleBtRadio,
        label: if snapshot.bt_enabled {
            "BT: Bật".into()
        } else {
            "BT: Tắt".into()
        },
        active: snapshot.bt_enabled,
    });
    hits.push(HitRegion {
        rect: (width - pad - 28.0, 12.0, width - pad, 36.0),
        action: PopupAction::Refresh,
        label: "↻".into(),
        active: false,
    });

    let mut y = 50.0f32;

    // Devices section — gắn nút "Ngắt" trực tiếp trên cùng hàng với thiết bị Bluetooth đang kết nối.
    let mut attached_bt_ids = Vec::new();
    for dev in &snapshot.devices {
        if dev.power == PowerState::Disconnected {
            continue;
        }
        let bt_match = if dev.is_bluetooth {
            snapshot
                .bt_devices
                .iter()
                .find(|b| b.connected && b.id == dev.id)
        } else {
            None
        };
        let has_disconnect_btn = bt_match.is_some();
        device_rows.push(DeviceRowLayout {
            y,
            device: dev.clone(),
            has_disconnect_btn,
        });
        if let Some(bt) = bt_match {
            attached_bt_ids.push(bt.id.clone());
            hits.push(HitRegion {
                rect: (width - pad - 48.0, y - 1.0, width - pad, y + 19.0),
                action: PopupAction::ToggleBtDevice {
                    address: bt.address,
                    name: bt.name.clone(),
                    connect: false,
                },
                label: "Ngắt".into(),
                active: false,
            });
        }
        y += 38.0;

        if let Some(ref dpi) = dev.dpi {
            let mut x = pad + 40.0;
            for &preset in dpi.presets.iter().take(4) {
                let chip_w = 54.0;
                hits.push(HitRegion {
                    rect: (x, y - 2.0, x + chip_w, y + 20.0),
                    action: PopupAction::SetG703Dpi(preset),
                    label: preset.to_string(),
                    active: dpi.current == preset,
                });
                x += chip_w + 6.0;
            }
            y += 28.0;
        }
    }

    // Nếu có thiết bị BT đang kết nối nhưng chưa nằm trong snapshot.devices (vd. test unit chỉ truyền bt_devices)
    for bt in snapshot
        .bt_devices
        .iter()
        .filter(|b| b.connected && !attached_bt_ids.contains(&b.id))
    {
        device_rows.push(DeviceRowLayout {
            y,
            device: BatteryDevice {
                id: bt.id.clone(),
                name: bt.name.clone(),
                kind: cuagear_core::model::DeviceKind::Audio,
                percent: bt.battery_pct,
                power: PowerState::Discharging,
                dpi: None,
                is_bluetooth: true,
            },
            has_disconnect_btn: true,
        });
        hits.push(HitRegion {
            rect: (width - pad - 48.0, y - 1.0, width - pad, y + 19.0),
            action: PopupAction::ToggleBtDevice {
                address: bt.address,
                name: bt.name.clone(),
                connect: false,
            },
            label: "Ngắt".into(),
            active: false,
        });
        y += 38.0;
    }

    if device_rows.is_empty() {
        y += 26.0;
    }

    let audio_divider_y = y + 4.0;
    y += 14.0;

    // Audio outputs: lọc hidden_audio, đưa preferred & default lên đầu, giới hạn số dòng để không bao giờ cắt mất hàng Mic/HFP dưới cùng.
    let mut outputs: Vec<AudioEndpoint> = snapshot
        .audio_endpoints
        .iter()
        .filter(|e| !e.is_input && !e.is_hands_free)
        .filter(|e| {
            !snapshot
                .config
                .hidden_audio
                .iter()
                .any(|h| contains_ci(&e.name, h))
        })
        .cloned()
        .collect();
    outputs.sort_by_key(|e| {
        let pref_idx = snapshot
            .config
            .preferred_outputs
            .iter()
            .position(|p| contains_ci(&e.name, p))
            .unwrap_or(99);
        (!e.is_default, pref_idx, e.name.clone())
    });

    // Dành sẵn 20 DIP tiêu đề Audio + 44 DIP hàng Mic/HFP + padding dưới cùng.
    let footer_reserve = 20.0 + 44.0;
    let max_output_rows = (((MAX_HEIGHT_DIP - (y + footer_reserve)) / 30.0).floor() as usize).clamp(1, 4);
    outputs.truncate(max_output_rows);

    y += 20.0;
    for ep in &outputs {
        hits.push(HitRegion {
            rect: (pad, y, width - pad, y + 26.0),
            action: PopupAction::SetAudioOutput(ep.id.clone()),
            label: ep.name.clone(),
            active: ep.is_default,
        });
        y += 30.0;
    }

    // Mic & HFP Guard row — luôn nằm gọn bên trong MAX_HEIGHT_DIP.
    let inputs: Vec<AudioEndpoint> = snapshot
        .audio_endpoints
        .iter()
        .filter(|e| e.is_input)
        .filter(|e| {
            !snapshot
                .config
                .hidden_audio
                .iter()
                .any(|h| contains_ci(&e.name, h))
        })
        .cloned()
        .collect();

    y += 6.0;
    let active_mic = inputs.iter().find(|e| e.is_default).or(inputs.first());
    if let Some(mic) = active_mic {
        let next_mic = if inputs.len() > 1 {
            let idx = inputs.iter().position(|e| e.id == mic.id).unwrap_or(0);
            inputs[(idx + 1) % inputs.len()].id.clone()
        } else {
            mic.id.clone()
        };
        hits.push(HitRegion {
            rect: (pad, y, width - pad - 104.0, y + 26.0),
            action: PopupAction::SetAudioInput(next_mic),
            label: format!("Mic: {}", short_audio_name(&mic.name)),
            active: false,
        });
    }
    hits.push(HitRegion {
        rect: (width - pad - 98.0, y, width - pad, y + 26.0),
        action: PopupAction::ToggleHfpGuard,
        label: if snapshot.config.hfp_guard {
            "Chặn HFP ✓".into()
        } else {
            "Chặn HFP".into()
        },
        active: snapshot.config.hfp_guard,
    });
    y += 38.0;

    Layout {
        height: y.clamp(160.0, MAX_HEIGHT_DIP),
        hits,
        device_rows,
        audio_divider_y,
    }
}

fn short_audio_name(name: &str) -> String {
    if let (Some(l), Some(r)) = (name.find('('), name.rfind(')'))
        && r > l + 1
    {
        let prefix = name[..l].trim();
        let inner = name[l + 1..r].trim();
        let generic_prefix = matches!(
            prefix.to_lowercase().as_str(),
            "speakers"
                | "headphones"
                | "headset"
                | "headset earphone"
                | "microphone"
                | "digital output"
                | "line out"
                | "line in"
        );
        if generic_prefix {
            return inner.trim_start_matches("2- ").to_string();
        }
        if !prefix.is_empty() {
            return prefix.to_string();
        }
    }
    name.to_string()
}

struct Palette {
    bg: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    card_hover: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    bar_bg: D2D1_COLOR_F,
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: rgba(28, 28, 30, 1.0),
            card: rgba(44, 44, 48, 1.0),
            card_hover: rgba(58, 58, 64, 1.0),
            accent: rgba(59, 130, 246, 1.0),
            text: rgba(244, 244, 245, 1.0),
            muted: rgba(161, 161, 170, 1.0),
            divider: rgba(63, 63, 70, 0.7),
            bar_bg: rgba(63, 63, 70, 1.0),
        }
    } else {
        Palette {
            bg: rgba(249, 249, 251, 1.0),
            card: rgba(235, 236, 240, 1.0),
            card_hover: rgba(222, 224, 230, 1.0),
            accent: rgba(37, 99, 235, 1.0),
            text: rgba(24, 24, 27, 1.0),
            muted: rgba(113, 113, 122, 1.0),
            divider: rgba(212, 212, 216, 0.9),
            bar_bg: rgba(212, 212, 216, 1.0),
        }
    }
}

struct PopupInner {
    controller: Arc<AppController>,
    d2d: ID2D1Factory,
    fmt_title: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    layout: Layout,
    hover_idx: Option<usize>,
    dark: bool,
}

impl PopupInner {
    fn new(controller: Arc<AppController>) -> Result<Self, String> {
        // SAFETY: Khởi tạo Direct2D & DirectWrite factory chuẩn Windows.
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| format!("D2D1CreateFactory lỗi: {e}"))?;
        // SAFETY: Tạo DirectWrite factory dùng chung.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
            .map_err(|e| format!("DWriteCreateFactory lỗi: {e}"))?;

        let make_fmt = |size: f32, bold: bool| -> Result<IDWriteTextFormat, String> {
            let font = wide("Segoe UI");
            let locale = wide("vi-VN");
            let weight = if bold {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            };
            // SAFETY: Chuỗi wide kết thúc bằng 0, factory hợp lệ.
            let fmt = unsafe {
                dwrite.CreateTextFormat(
                    PCWSTR(font.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(locale.as_ptr()),
                )
            }
            .map_err(|e| format!("CreateTextFormat lỗi: {e}"))?;
            // SAFETY: Cấu hình canh giữa dọc và không xuống dòng.
            unsafe {
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
            Ok(fmt)
        };

        let fmt_title = make_fmt(14.0, true)?;
        let fmt_body = make_fmt(12.5, false)?;
        let fmt_small = make_fmt(11.0, false)?;
        let snap = controller.snapshot();
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);

        Ok(Self {
            controller,
            d2d,
            fmt_title,
            fmt_body,
            fmt_small,
            target: None,
            layout,
            hover_idx: None,
            dark: is_dark_mode(),
        })
    }

    fn ensure_target(&mut self, hwnd: HWND, px_w: u32, px_h: u32) -> Option<ID2D1HwndRenderTarget> {
        if let Some(ref rt) = self.target {
            // SAFETY: Resize render target khớp kích thước cửa sổ hiện tại.
            let _ = unsafe {
                rt.Resize(&D2D_SIZE_U {
                    width: px_w.max(1),
                    height: px_h.max(1),
                })
            };
            return Some(rt.clone());
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES::default();
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: px_w.max(1),
                height: px_h.max(1),
            },
            ..Default::default()
        };
        // SAFETY: Tạo HwndRenderTarget gắn với cửa sổ popup hợp lệ.
        let rt = unsafe { self.d2d.CreateHwndRenderTarget(&props, &hwnd_props) }.ok()?;
        self.target = Some(rt.clone());
        Some(rt)
    }

    fn paint(&mut self, hwnd: HWND) {
        let snap = self.controller.snapshot();
        self.dark = is_dark_mode();
        self.layout = compute_layout(&snap, POPUP_WIDTH_DIP);

        // SAFETY: Lấy DPI cửa sổ để quy đổi DIP sang pixel.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
        let scale = dpi / 96.0;
        let px_w = (POPUP_WIDTH_DIP * scale).round() as u32;
        let px_h = (self.layout.height * scale).round() as u32;

        let Some(rt) = self.ensure_target(hwnd, px_w, px_h) else {
            return;
        };
        let pal = palette(self.dark);

        // SAFETY: Mọi lời gọi vẽ Direct2D nằm trong cặp BeginDraw / EndDraw trên cùng luồng STA.
        unsafe {
            rt.SetDpi(dpi, dpi);
            rt.BeginDraw();
            rt.Clear(Some(&pal.bg));

            let Ok(br_text) = rt.CreateSolidColorBrush(&pal.text, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_muted) = rt.CreateSolidColorBrush(&pal.muted, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_card) = rt.CreateSolidColorBrush(&pal.card, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_hover) = rt.CreateSolidColorBrush(&pal.card_hover, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_accent) = rt.CreateSolidColorBrush(&pal.accent, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_div) = rt.CreateSolidColorBrush(&pal.divider, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_bar_bg) = rt.CreateSolidColorBrush(&pal.bar_bg, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };

            let draw_text = |text: &str,
                             fmt: &IDWriteTextFormat,
                             rect: D2D_RECT_F,
                             brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
                             align| {
                let _ = fmt.SetTextAlignment(align);
                let w: Vec<u16> = text.encode_utf16().collect();
                rt.DrawText(
                    &w,
                    fmt,
                    &rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );
            };

            // Title
            draw_text(
                "cuagear",
                &self.fmt_title,
                D2D_RECT_F {
                    left: 14.0,
                    top: 10.0,
                    right: 160.0,
                    bottom: 38.0,
                },
                &br_text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: 14.0,
                    top: 43.0,
                    right: POPUP_WIDTH_DIP - 14.0,
                    bottom: 44.0,
                },
                &br_div,
            );

            // Devices
            if self.layout.device_rows.is_empty() {
                draw_text(
                    "Chưa thấy thiết bị pin đang kết nối",
                    &self.fmt_small,
                    D2D_RECT_F {
                        left: 14.0,
                        top: 52.0,
                        right: POPUP_WIDTH_DIP - 14.0,
                        bottom: 74.0,
                    },
                    &br_muted,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
            }
            for row in &self.layout.device_rows {
                let d = &row.device;
                let sleeping = d.power == PowerState::Sleep;
                let name_brush = if sleeping { &br_muted } else { &br_text };
                let right_edge = if row.has_disconnect_btn {
                    POPUP_WIDTH_DIP - 68.0
                } else {
                    POPUP_WIDTH_DIP - 14.0
                };
                draw_text(
                    &d.name,
                    &self.fmt_body,
                    D2D_RECT_F {
                        left: 14.0,
                        top: row.y,
                        right: right_edge - 62.0,
                        bottom: row.y + 18.0,
                    },
                    name_brush,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                let pct_label = match (d.percent, d.power) {
                    (Some(p), PowerState::Charging) => format!("⚡ {p}%"),
                    (Some(p), PowerState::Full) => format!("✓ {p}%"),
                    (Some(p), PowerState::Sleep) => format!("{p}% ngủ"),
                    (Some(p), _) => format!("{p}%"),
                    (None, PowerState::Sleep) => "ngủ".into(),
                    (None, _) => "--".into(),
                };
                draw_text(
                    &pct_label,
                    &self.fmt_body,
                    D2D_RECT_F {
                        left: right_edge - 76.0,
                        top: row.y,
                        right: right_edge,
                        bottom: row.y + 18.0,
                    },
                    name_brush,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );

                // Progress bar
                let bar_y = row.y + 22.0;
                let bar_w = POPUP_WIDTH_DIP - 28.0;
                let bar_bg_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 14.0,
                        top: bar_y,
                        right: 14.0 + bar_w,
                        bottom: bar_y + 6.0,
                    },
                    radiusX: 3.0,
                    radiusY: 3.0,
                };
                rt.FillRoundedRectangle(&bar_bg_rr, &br_bar_bg);

                if let Some(p) = d.percent {
                    let tier = if sleeping {
                        BatteryTier::Idle
                    } else if p <= snap.config.low_battery_pct {
                        BatteryTier::Low
                    } else if p <= 50 {
                        BatteryTier::Medium
                    } else {
                        BatteryTier::Good
                    };
                    let (r, g, b) = super::tray::tier_color_rgb(tier);
                    if let Ok(br_fill) = rt.CreateSolidColorBrush(&rgba(r, g, b, 1.0), None) {
                        let fill_w = (bar_w * (p.min(100) as f32 / 100.0)).max(4.0);
                        let fill_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 14.0,
                                top: bar_y,
                                right: 14.0 + fill_w,
                                bottom: bar_y + 6.0,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        rt.FillRoundedRectangle(&fill_rr, &br_fill);
                    }
                }

                if d.dpi.is_some() {
                    draw_text(
                        "DPI",
                        &self.fmt_small,
                        D2D_RECT_F {
                            left: 14.0,
                            top: row.y + 36.0,
                            right: 52.0,
                            bottom: row.y + 58.0,
                        },
                        &br_muted,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                }
            }

            // Audio section divider & label
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: 14.0,
                    top: self.layout.audio_divider_y,
                    right: POPUP_WIDTH_DIP - 14.0,
                    bottom: self.layout.audio_divider_y + 1.0,
                },
                &br_div,
            );
            draw_text(
                "Loa / Tai nghe",
                &self.fmt_small,
                D2D_RECT_F {
                    left: 14.0,
                    top: self.layout.audio_divider_y + 6.0,
                    right: 180.0,
                    bottom: self.layout.audio_divider_y + 24.0,
                },
                &br_muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );

            // Interactive pills & rows
            for (idx, hit) in self.layout.hits.iter().enumerate() {
                let (l, t, r, b) = hit.rect;
                let hovered = self.hover_idx == Some(idx);
                let fill = if hit.active {
                    &br_accent
                } else if hovered {
                    &br_hover
                } else {
                    &br_card
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: l,
                        top: t,
                        right: r,
                        bottom: b,
                    },
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                rt.FillRoundedRectangle(&rr, fill);

                let is_output_row = matches!(hit.action, PopupAction::SetAudioOutput(_));
                let is_mic_row = matches!(hit.action, PopupAction::SetAudioInput(_));
                let text_brush = if hit.active {
                    rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)
                        .unwrap_or_else(|_| br_text.clone())
                } else {
                    br_text.clone()
                };
                let (label, align, pad_x) = if is_output_row {
                    let bullet = if hit.active { "● " } else { "○ " };
                    (
                        format!("{bullet}{}", short_audio_name(&hit.label)),
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        8.0,
                    )
                } else if is_mic_row {
                    (hit.label.clone(), DWRITE_TEXT_ALIGNMENT_LEADING, 8.0)
                } else {
                    (hit.label.clone(), DWRITE_TEXT_ALIGNMENT_CENTER, 4.0)
                };
                draw_text(
                    &label,
                    &self.fmt_small,
                    D2D_RECT_F {
                        left: l + pad_x,
                        top: t,
                        right: r - pad_x,
                        bottom: b,
                    },
                    &text_brush,
                    align,
                );
            }

            if rt.EndDraw(None, None).is_err() {
                self.target = None;
            }
        }
    }

    fn hit_test(&self, dip_x: f32, dip_y: f32) -> Option<usize> {
        self.layout.hits.iter().position(|h| {
            let (l, t, r, b) = h.rect;
            dip_x >= l && dip_x <= r && dip_y >= t && dip_y <= b
        })
    }

    fn dispatch(&self, action: &PopupAction) {
        let cmd = match action {
            PopupAction::ToggleBtRadio => {
                WorkerCmd::SetBtRadio(!self.controller.snapshot().bt_enabled)
            }
            PopupAction::Refresh => WorkerCmd::RefreshNow,
            PopupAction::SetG703Dpi(d) => WorkerCmd::SetG703Dpi(*d),
            PopupAction::ToggleBtDevice {
                address,
                name,
                connect,
            } => WorkerCmd::ToggleBtDevice {
                address: *address,
                name: name.clone(),
                connect: *connect,
            },
            PopupAction::SetAudioOutput(id) => WorkerCmd::SetAudioOutput(id.clone()),
            PopupAction::SetAudioInput(id) => WorkerCmd::SetAudioInput(id.clone()),
            PopupAction::ToggleHfpGuard => WorkerCmd::ToggleHfpGuard,
        };
        self.controller.send(cmd);
    }
}

pub struct PopupWindow {
    hwnd: HWND,
    inner: Box<RefCell<PopupInner>>,
    last_anchor: Option<RECT>,
}

impl PopupWindow {
    pub fn create(controller: Arc<AppController>) -> Result<Self, String> {
        let inner = Box::new(RefCell::new(PopupInner::new(controller)?));
        let cls = wide(POPUP_CLASS);
        // SAFETY: Đăng ký class popup Win32, lưu *const RefCell vào GWLP_USERDATA tránh aliasing UB.
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW lỗi: {e}"))?;
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(popup_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                344,
                260,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW(popup) lỗi: {e}"))?;

            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corner).cast(),
                size_of_val(&corner) as u32,
            );
            let dark_val: i32 = i32::from(is_dark_mode());
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                std::ptr::from_ref(&dark_val).cast(),
                size_of_val(&dark_val) as u32,
            );
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, std::ptr::from_ref(&*inner) as isize);
            hwnd
        };
        Ok(Self {
            hwnd,
            inner,
            last_anchor: None,
        })
    }

    pub fn toggle(&mut self, anchor: Option<RECT>) {
        // SAFETY: Kiểm tra trạng thái hiển thị của cửa sổ popup hợp lệ.
        if unsafe { IsWindowVisible(self.hwnd).as_bool() } {
            self.hide();
        } else {
            self.show(anchor);
        }
    }

    pub fn show(&mut self, anchor: Option<RECT>) {
        self.last_anchor = anchor;
        if let Ok(inner) = self.inner.try_borrow() {
            inner.controller.send(WorkerCmd::RefreshNow);
        }
        self.position_and_show(anchor);
    }

    pub fn hide(&mut self) {
        // SAFETY: Ẩn cửa sổ popup hợp lệ (không giữ borrow nào).
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn refresh(&mut self) {
        // SAFETY: Chỉ vẽ lại khi popup đang hiện; tái sử dụng `last_anchor` để popup không bị nhảy vị trí.
        if unsafe { IsWindowVisible(self.hwnd).as_bool() } {
            self.resize_for_content(self.last_anchor);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn position_and_show(&mut self, anchor: Option<RECT>) {
        self.resize_for_content(anchor);
        // SAFETY: Hiện popup và đưa lên foreground để click ra ngoài kích hoạt WA_INACTIVE.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn resize_for_content(&mut self, anchor: Option<RECT>) {
        let height = if let Ok(mut inner) = self.inner.try_borrow_mut() {
            let snap = inner.controller.snapshot();
            inner.layout = compute_layout(&snap, POPUP_WIDTH_DIP);
            inner.layout.height
        } else {
            return;
        };
        // SAFETY: Tính tọa độ neo phía trên khay hệ thống, kẹp gọn trong vùng work area màn hình.
        unsafe {
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let w = (POPUP_WIDTH_DIP * scale).round() as i32;
            let h = (height * scale).round() as i32;

            let pt = match anchor {
                Some(r) => POINT {
                    x: (r.left + r.right) / 2,
                    y: r.top,
                },
                None => {
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    p
                }
            };
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (x, y) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                compute_popup_origin(anchor, mi.rcWork, w, h)
            } else {
                (pt.x - w / 2, pt.y - h - 10)
            };
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER);
        }
    }
}

impl Drop for PopupWindow {
    fn drop(&mut self) {
        // SAFETY: Xóa con trỏ GWLP_USERDATA trước khi hủy cửa sổ.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Con trỏ RefCell<PopupInner> được gán trong PopupWindow::create và xóa trước DestroyWindow.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<PopupInner>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let cell = unsafe { &*ptr };

    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint đúng chuẩn Win32; dùng try_borrow_mut tránh aliasing UB.
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
                if let Ok(mut inner) = cell.try_borrow_mut() {
                    inner.paint(hwnd);
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            // SAFETY: Lấy DPI cửa sổ để đổi sang DIP.
            let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
            let changed = cell.try_borrow_mut().ok().is_some_and(|mut inner| {
                let next = inner.hit_test(x / scale, y / scale);
                if next != inner.hover_idx {
                    inner.hover_idx = next;
                    true
                } else {
                    false
                }
            });
            if changed {
                // SAFETY: Yêu cầu vẽ lại hover state sau khi đã nhả borrow.
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            // SAFETY: Đổi tọa độ pixel sang DIP.
            let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
            if let Ok(inner) = cell.try_borrow()
                && let Some(idx) = inner.hit_test(x / scale, y / scale)
            {
                let action = inner.layout.hits[idx].action.clone();
                inner.dispatch(&action);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // SAFETY: Click ra ngoài tự ẩn popup (không giữ borrow nào).
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                // SAFETY: Nhấn Esc tự ẩn popup (không giữ borrow nào).
                unsafe {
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
    use cuagear_core::config::Config;
    use cuagear_core::model::{
        AudioEndpoint, BatteryDevice, BluetoothDevice, DeviceKind, DpiState, PowerState,
    };

    #[test]
    fn layout_height_clamped_and_produces_g703_dpi_chips() {
        let snap = AppSnapshot {
            devices: vec![
                BatteryDevice {
                    id: "g703".into(),
                    name: "G703 LIGHTSPEED".into(),
                    kind: DeviceKind::Mouse,
                    percent: Some(84),
                    power: PowerState::Charging,
                    dpi: Some(DpiState {
                        current: 1600,
                        presets: vec![800, 1600, 3200],
                    }),
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "monsgeek-m1w".into(),
                    name: "MonsGeek M1W".into(),
                    kind: DeviceKind::Keyboard,
                    percent: Some(62),
                    power: PowerState::Discharging,
                    dpi: None,
                    is_bluetooth: false,
                },
            ],
            ..Default::default()
        };
        let layout = compute_layout(&snap, 340.0);
        assert!(layout.height <= 420.0);
        let dpi_hits: Vec<u16> = layout
            .hits
            .iter()
            .filter_map(|h| match h.action {
                PopupAction::SetG703Dpi(d) => Some(d),
                _ => None,
            })
            .collect();
        assert_eq!(dpi_hits, vec![800, 1600, 3200]);
    }

    #[test]
    fn layout_hides_configured_audio_endpoints_and_prioritizes_preferred() {
        let snap = AppSnapshot {
            config: Config {
                preferred_outputs: vec!["SMSL USB DAC".into()],
                hidden_audio: vec!["HP Z27n".into(), "Sculptor".into()],
                ..Default::default()
            },
            audio_endpoints: vec![
                AudioEndpoint {
                    id: "hp".into(),
                    name: "HP Z27n (NVIDIA)".into(),
                    is_input: false,
                    is_default: false,
                    is_default_comm: false,
                    is_hands_free: false,
                    is_bluetooth: false,
                },
                AudioEndpoint {
                    id: "lg".into(),
                    name: "LG ULTRAFINE".into(),
                    is_input: false,
                    is_default: false,
                    is_default_comm: false,
                    is_hands_free: false,
                    is_bluetooth: false,
                },
                AudioEndpoint {
                    id: "smsl".into(),
                    name: "Speakers (2- SMSL USB DAC)".into(),
                    is_input: false,
                    is_default: true,
                    is_default_comm: true,
                    is_hands_free: false,
                    is_bluetooth: false,
                },
                AudioEndpoint {
                    id: "sc".into(),
                    name: "Sculptor".into(),
                    is_input: false,
                    is_default: false,
                    is_default_comm: false,
                    is_hands_free: false,
                    is_bluetooth: false,
                },
            ],
            ..Default::default()
        };
        let layout = compute_layout(&snap, 340.0);
        let names: Vec<&str> = layout
            .hits
            .iter()
            .filter(|h| matches!(h.action, PopupAction::SetAudioOutput(_)))
            .map(|h| h.label.as_str())
            .collect();
        assert_eq!(names, vec!["Speakers (2- SMSL USB DAC)", "LG ULTRAFINE"]);
    }

    #[test]
    fn layout_appends_connected_bt_devices_only() {
        let snap = AppSnapshot {
            bt_devices: vec![
                BluetoothDevice {
                    id: "bt-1".into(),
                    name: "AirPods 3".into(),
                    address: 0x112233445566,
                    connected: true,
                    battery_pct: Some(80),
                },
                BluetoothDevice {
                    id: "bt-2".into(),
                    name: "Old Speaker".into(),
                    address: 0xAABBCCDDEEFF,
                    connected: false,
                    battery_pct: None,
                },
            ],
            ..Default::default()
        };
        let layout = compute_layout(&snap, 340.0);
        let bt_hits: Vec<u64> = layout
            .hits
            .iter()
            .filter_map(|h| match h.action {
                PopupAction::ToggleBtDevice { address, .. } => Some(address),
                _ => None,
            })
            .collect();
        assert_eq!(bt_hits, vec![0x112233445566]);
    }

    #[test]
    fn bt_disconnect_pill_is_inline_and_mic_hfp_row_never_clipped() {
        let snap = AppSnapshot {
            devices: vec![
                BatteryDevice {
                    id: "g703".into(),
                    name: "G703 LIGHTSPEED".into(),
                    kind: DeviceKind::Mouse,
                    percent: Some(84),
                    power: PowerState::Charging,
                    dpi: Some(DpiState {
                        current: 1600,
                        presets: vec![800, 1600, 3200],
                    }),
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "monsgeek-m1w".into(),
                    name: "MonsGeek M1W".into(),
                    kind: DeviceKind::Keyboard,
                    percent: Some(62),
                    power: PowerState::Discharging,
                    dpi: None,
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "bt-1".into(),
                    name: "AirPods 3".into(),
                    kind: DeviceKind::Audio,
                    percent: Some(80),
                    power: PowerState::Discharging,
                    dpi: None,
                    is_bluetooth: true,
                },
                BatteryDevice {
                    id: "bt-2".into(),
                    name: "Sony WH".into(),
                    kind: DeviceKind::Audio,
                    percent: Some(50),
                    power: PowerState::Discharging,
                    dpi: None,
                    is_bluetooth: true,
                },
            ],
            bt_devices: vec![
                BluetoothDevice {
                    id: "bt-1".into(),
                    name: "AirPods 3".into(),
                    address: 0x11,
                    connected: true,
                    battery_pct: Some(80),
                },
                BluetoothDevice {
                    id: "bt-2".into(),
                    name: "Sony WH".into(),
                    address: 0x22,
                    connected: true,
                    battery_pct: Some(50),
                },
            ],
            audio_endpoints: (0..4)
                .map(|i| AudioEndpoint {
                    id: format!("out-{i}"),
                    name: format!("Speaker {i}"),
                    is_input: false,
                    is_default: i == 0,
                    is_default_comm: i == 0,
                    is_hands_free: false,
                    is_bluetooth: false,
                })
                .chain(std::iter::once(AudioEndpoint {
                    id: "mic".into(),
                    name: "Microphone (LCS USB Audio)".into(),
                    is_input: true,
                    is_default: true,
                    is_default_comm: true,
                    is_hands_free: false,
                    is_bluetooth: false,
                }))
                .collect(),
            ..Default::default()
        };
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);
        assert!(layout.height <= MAX_HEIGHT_DIP);
        let hfp = layout
            .hits
            .iter()
            .find(|h| matches!(h.action, PopupAction::ToggleHfpGuard))
            .unwrap();
        assert!(hfp.rect.3 <= layout.height);

        let bt1_row = layout
            .device_rows
            .iter()
            .find(|r| r.device.id == "bt-1")
            .unwrap();
        let bt1_btn = layout
            .hits
            .iter()
            .find(|h| matches!(h.action, PopupAction::ToggleBtDevice { address: 0x11, .. }))
            .unwrap();
        assert!((bt1_btn.rect.1 - bt1_row.y).abs() <= 4.0);
    }

    #[test]
    fn compute_popup_origin_keeps_anchor_when_present() {
        let wa = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let anchor = RECT {
            left: 1200,
            top: 1040,
            right: 1232,
            bottom: 1080,
        };
        let (x, y) = compute_popup_origin(Some(anchor), wa, 344, 300);
        assert_eq!(x, 1216 - 172);
        assert_eq!(y, 1040 - 300 - 10);
    }

    #[test]
    fn short_audio_name_preserves_monitor_names_and_extracts_dac_name() {
        assert_eq!(short_audio_name("Speakers (2- SMSL USB DAC)"), "SMSL USB DAC");
        assert_eq!(
            short_audio_name("Microphone (LCS USB Audio)"),
            "LCS USB Audio"
        );
        assert_eq!(
            short_audio_name("Digital Output (Realtek USB2.0 Audio)"),
            "Realtek USB2.0 Audio"
        );
        assert_eq!(
            short_audio_name("LG ULTRAFINE (NVIDIA High Definition Audio)"),
            "LG ULTRAFINE"
        );
        assert_eq!(
            short_audio_name("HP Z27n (NVIDIA High Definition Audio)"),
            "HP Z27n"
        );
    }
}
