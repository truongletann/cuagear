use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cuagear_core::model::{AudioEndpoint, BatteryDevice, DeviceKind, G703LedMode, PowerState};
use cuagear_core::tray_summary::BatteryTier;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory,
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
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
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, IDC_ARROW, IsWindowVisible, LoadCursorW, RegisterClassW,
    SW_HIDE, SW_SHOW, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;
use windows_numerics::Vector2;

use super::{is_dark_mode, wide};
use crate::state::{AppController, AppSnapshot, WorkerCmd};

const POPUP_CLASS: &str = "CuagearPopupWnd";
pub const POPUP_WIDTH_DIP: f32 = 348.0;
const MAX_HEIGHT_DIP: f32 = 456.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupAction {
    ToggleBtRadio,
    Refresh,
    ToggleTrayPin(String),
    SetG703Dpi(u16),
    SetG703Led(G703LedMode),
    G703HueSpectrum,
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
    pub card_bottom: f32,
    pub dpi_track: Option<(f32, f32, f32, f32)>,
    pub led_row_y: Option<f32>,
    pub airpods_row_y: Option<f32>,
    pub device: BatteryDevice,
    pub has_bt_btn: bool,
    pub is_pinned: bool,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub height: f32,
    pub hits: Vec<HitRegion>,
    pub device_rows: Vec<DeviceRowLayout>,
    pub audio_header_y: f32,
    pub audio_card_rect: Option<(f32, f32, f32, f32)>,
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

    // Header (y: 12..38)
    hits.push(HitRegion {
        rect: (width - pad - 110.0, 12.0, width - pad - 36.0, 36.0),
        action: PopupAction::ToggleBtRadio,
        label: if snapshot.bt_enabled {
            "BT: Bật".into()
        } else {
            "BT: Tắt".into()
        },
        active: snapshot.bt_enabled,
    });
    hits.push(HitRegion {
        rect: (width - pad - 30.0, 12.0, width - pad, 36.0),
        action: PopupAction::Refresh,
        label: String::new(),
        active: false,
    });

    let mut y = 48.0f32;
    let pinned_id = snapshot.config.tray_device.as_deref();

    // Build combined device list (matching connected AND paired AirPods BT devices)
    struct BtBtnInfo {
        address: u64,
        name: String,
        connected: bool,
    }
    let mut attached_bt_ids = Vec::new();
    let mut render_devices: Vec<(BatteryDevice, Option<BtBtnInfo>)> = Vec::new();
    for dev in &snapshot.devices {
        if dev.power == PowerState::Disconnected {
            continue;
        }
        let bt_info = if dev.is_bluetooth {
            snapshot
                .bt_devices
                .iter()
                .find(|b| b.id == dev.id)
                .map(|b| {
                    attached_bt_ids.push(b.id.clone());
                    BtBtnInfo {
                        address: b.address,
                        name: b.name.clone(),
                        connected: b.connected,
                    }
                })
        } else {
            None
        };
        render_devices.push((dev.clone(), bt_info));
    }
    for bt in snapshot
        .bt_devices
        .iter()
        .filter(|b| b.connected && !attached_bt_ids.contains(&b.id))
    {
        render_devices.push((
            BatteryDevice {
                id: bt.id.clone(),
                name: bt.name.clone(),
                kind: DeviceKind::Audio,
                percent: bt.battery_pct,
                power: PowerState::Discharging,
                dpi: None,
                airpods: None,
                is_bluetooth: true,
            },
            Some(BtBtnInfo {
                address: bt.address,
                name: bt.name.clone(),
                connected: true,
            }),
        ));
    }

    // Compact device cards when >2 devices so footer always fits inside MAX_HEIGHT_DIP
    let compact = render_devices.len() > 2;
    let base_card_h = if compact { 44.0 } else { 52.0 };
    let card_gap = if compact { 6.0 } else { 8.0 };

    for (dev, bt_info) in render_devices {
        let has_dpi = dev.dpi.is_some();
        let has_led = dev.id == "g703" && has_dpi;
        let has_airpods = dev.airpods.is_some();
        let card_h = if has_dpi && has_led {
            base_card_h + 60.0
        } else if has_dpi {
            base_card_h + 32.0
        } else if has_airpods {
            base_card_h + 26.0
        } else {
            base_card_h
        };
        let card_top = y;
        let card_bottom = card_top + card_h;
        let is_pinned = pinned_id == Some(dev.id.as_str());
        let has_bt_btn = bt_info.is_some();

        // Clickable device header to pin/unpin battery on tray icon
        let pin_right = if has_bt_btn {
            width - pad - 70.0
        } else {
            width - pad - 6.0
        };
        hits.push(HitRegion {
            rect: (pad + 4.0, card_top + 4.0, pin_right, card_top + 30.0),
            action: PopupAction::ToggleTrayPin(dev.id.clone()),
            label: dev.name.clone(),
            active: is_pinned,
        });

        if let Some(bt) = bt_info {
            let is_connected = bt.connected;
            let btn_w = if is_connected { 46.0 } else { 60.0 };
            hits.push(HitRegion {
                rect: (
                    width - pad - btn_w - 8.0,
                    card_top + 7.0,
                    width - pad - 8.0,
                    card_top + 27.0,
                ),
                action: PopupAction::ToggleBtDevice {
                    address: bt.address,
                    name: bt.name,
                    connect: !is_connected,
                },
                label: if is_connected {
                    "Ngắt".into()
                } else {
                    "Kết nối".into()
                },
                active: !is_connected,
            });
        }

        let airpods_row_y = has_airpods.then_some(card_top + base_card_h - 4.0);

        let dpi_track = if let Some(ref dpi) = dev.dpi {
            let track_top = card_top + base_card_h - 4.0;
            let track_bottom = track_top + 26.0;
            let track_left = pad + 44.0;
            let track_right = width - pad - 10.0;
            let count = dpi.presets.len().clamp(1, 4);
            let seg_w = (track_right - track_left - 4.0) / count as f32;
            for (i, &preset) in dpi.presets.iter().take(4).enumerate() {
                let l = track_left + 2.0 + i as f32 * seg_w;
                let r = l + seg_w;
                hits.push(HitRegion {
                    rect: (l, track_top + 2.0, r, track_bottom - 2.0),
                    action: PopupAction::SetG703Dpi(preset),
                    label: preset.to_string(),
                    active: dpi.current == preset,
                });
            }
            Some((track_left, track_top, track_right, track_bottom))
        } else {
            None
        };

        let led_row_y = if has_led {
            let ly = card_top + base_card_h + 28.0;
            let active_led = snapshot
                .config
                .g703_led
                .as_deref()
                .and_then(G703LedMode::parse);
            let mut x = pad + 44.0;
            let row_h = 20.0;

            // Nút Tắt (58..88)
            hits.push(HitRegion {
                rect: (x, ly, x + 30.0, ly + row_h),
                action: PopupAction::SetG703Led(G703LedMode::Off),
                label: "Tắt".into(),
                active: active_led == Some(G703LedMode::Off),
            });
            x += 35.0;

            // Chấm màu Trắng thuần (93..111) vì trắng không nằm trên dải cầu vồng Hue
            let white_mode = G703LedMode::Fixed(255, 255, 255);
            hits.push(HitRegion {
                rect: (x, ly + 1.0, x + 18.0, ly + 19.0),
                action: PopupAction::SetG703Led(white_mode),
                label: String::new(),
                active: active_led == Some(white_mode),
            });
            x += 23.0;

            // Dải chọn màu cầu vồng trực tiếp (116..244): bấm hoặc kéo trực tiếp đổi màu G703 ngay!
            let spec_right = width - pad - 10.0 - 78.0;
            let hue_active = matches!(
                active_led,
                Some(G703LedMode::Fixed(r, g, b)) if rgb_to_hue(r, g, b).is_some()
            );
            hits.push(HitRegion {
                rect: (x, ly + 2.0, spec_right, ly + row_h - 2.0),
                action: PopupAction::G703HueSpectrum,
                label: String::new(),
                active: hue_active,
            });
            x = spec_right + 5.0;

            // Cycle (Đổi màu liên tục)
            hits.push(HitRegion {
                rect: (x, ly, x + 40.0, ly + row_h),
                action: PopupAction::SetG703Led(G703LedMode::Cycle),
                label: "Cycle".into(),
                active: active_led == Some(G703LedMode::Cycle),
            });
            x += 44.0;

            // Pin (Tự đổi màu theo % pin)
            hits.push(HitRegion {
                rect: (x, ly, width - pad - 10.0, ly + row_h),
                action: PopupAction::SetG703Led(G703LedMode::Battery),
                label: "Pin".into(),
                active: active_led == Some(G703LedMode::Battery),
            });

            Some(ly)
        } else {
            None
        };

        device_rows.push(DeviceRowLayout {
            y: card_top,
            card_bottom,
            dpi_track,
            led_row_y,
            airpods_row_y,
            device: dev,
            has_bt_btn,
            is_pinned,
        });
        y = card_bottom + card_gap;
    }

    if device_rows.is_empty() {
        y += 32.0;
    }

    // Audio section
    let audio_header_y = y + 2.0;
    y += 22.0;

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

    // Reserve footer (Mic + HFP Guard row = 42 DIP + bottom pad 12 DIP)
    let row_h = 28.0f32;
    let footer_reserve = 52.0f32;
    let max_output_rows = (((MAX_HEIGHT_DIP - (y + footer_reserve)) / row_h).floor() as usize).clamp(1, 4);
    outputs.truncate(max_output_rows);

    let audio_card_rect = if !outputs.is_empty() {
        let top = y;
        for ep in &outputs {
            hits.push(HitRegion {
                rect: (pad + 4.0, y + 2.0, width - pad - 4.0, y + row_h - 2.0),
                action: PopupAction::SetAudioOutput(ep.id.clone()),
                label: ep.name.clone(),
                active: ep.is_default,
            });
            y += row_h;
        }
        Some((pad, top, width - pad, y))
    } else {
        None
    };

    // Footer: Mic + HFP Guard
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

    y += 10.0;
    let active_mic = inputs.iter().find(|e| e.is_default).or(inputs.first());
    if let Some(mic) = active_mic {
        let next_mic = if inputs.len() > 1 {
            let idx = inputs.iter().position(|e| e.id == mic.id).unwrap_or(0);
            inputs[(idx + 1) % inputs.len()].id.clone()
        } else {
            mic.id.clone()
        };
        hits.push(HitRegion {
            rect: (pad, y, width - pad - 106.0, y + 28.0),
            action: PopupAction::SetAudioInput(next_mic),
            label: short_audio_name(&mic.name),
            active: false,
        });
    }
    hits.push(HitRegion {
        rect: (width - pad - 100.0, y, width - pad, y + 28.0),
        action: PopupAction::ToggleHfpGuard,
        label: "Chặn HFP".into(),
        active: snapshot.config.hfp_guard,
    });
    y += 40.0;

    Layout {
        height: y.clamp(170.0, MAX_HEIGHT_DIP),
        hits,
        device_rows,
        audio_header_y,
        audio_card_rect,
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
    canvas: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    card_border: D2D1_COLOR_F,
    outer_border: D2D1_COLOR_F,
    pill: D2D1_COLOR_F,
    pill_hover: D2D1_COLOR_F,
    track: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    accent_soft: D2D1_COLOR_F,
    accent_border: D2D1_COLOR_F,
    green: D2D1_COLOR_F,
    green_soft: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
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
            canvas: rgba(24, 25, 28, 1.0),
            card: rgba(35, 37, 42, 1.0),
            card_border: rgba(255, 255, 255, 0.07),
            outer_border: rgba(255, 255, 255, 0.10),
            pill: rgba(46, 49, 56, 1.0),
            pill_hover: rgba(58, 62, 71, 1.0),
            track: rgba(24, 25, 28, 1.0),
            accent: rgba(96, 165, 250, 1.0),
            accent_soft: rgba(59, 130, 246, 0.20),
            accent_border: rgba(96, 165, 250, 0.45),
            green: rgba(52, 211, 153, 1.0),
            green_soft: rgba(16, 185, 129, 0.18),
            text: rgba(244, 244, 246, 1.0),
            muted: rgba(156, 163, 175, 1.0),
            bar_bg: rgba(55, 58, 67, 1.0),
        }
    } else {
        Palette {
            canvas: rgba(243, 244, 246, 1.0),
            card: rgba(255, 255, 255, 1.0),
            card_border: rgba(15, 23, 42, 0.07),
            outer_border: rgba(15, 23, 42, 0.10),
            pill: rgba(235, 237, 242, 1.0),
            pill_hover: rgba(224, 227, 234, 1.0),
            track: rgba(238, 240, 244, 1.0),
            accent: rgba(37, 99, 235, 1.0),
            accent_soft: rgba(37, 99, 235, 0.10),
            accent_border: rgba(37, 99, 235, 0.30),
            green: rgba(21, 128, 61, 1.0),
            green_soft: rgba(22, 163, 74, 0.12),
            text: rgba(17, 24, 39, 1.0),
            muted: rgba(107, 114, 128, 1.0),
            bar_bg: rgba(226, 232, 240, 1.0),
        }
    }
}

unsafe fn draw_device_icon(
    rt: &ID2D1HwndRenderTarget,
    kind: DeviceKind,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
) {
    // SAFETY: Caller đang nằm trong cặp BeginDraw/EndDraw.
    unsafe {
        match kind {
            DeviceKind::Mouse => {
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 3.0,
                        top: y + 1.0,
                        right: x + 13.0,
                        bottom: y + 15.0,
                    },
                    radiusX: 5.0,
                    radiusY: 5.0,
                };
                rt.DrawRoundedRectangle(&body, brush, 1.35, None);
                rt.DrawLine(
                    Vector2::new(x + 8.0, y + 4.0),
                    Vector2::new(x + 8.0, y + 7.5),
                    brush,
                    1.5,
                    None,
                );
            }
            DeviceKind::Keyboard => {
                let frame = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 1.0,
                        top: y + 3.0,
                        right: x + 15.0,
                        bottom: y + 13.0,
                    },
                    radiusX: 2.5,
                    radiusY: 2.5,
                };
                rt.DrawRoundedRectangle(&frame, brush, 1.35, None);
                for kx in [4.0, 7.0, 10.0, 12.5] {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: x + kx - 0.8,
                            top: y + 6.0,
                            right: x + kx + 0.8,
                            bottom: y + 7.6,
                        },
                        brush,
                    );
                }
                rt.DrawLine(
                    Vector2::new(x + 4.5, y + 10.2),
                    Vector2::new(x + 11.5, y + 10.2),
                    brush,
                    1.4,
                    None,
                );
            }
            DeviceKind::Audio | DeviceKind::Other => {
                let band = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 2.5,
                        top: y + 2.0,
                        right: x + 13.5,
                        bottom: y + 11.0,
                    },
                    radiusX: 5.5,
                    radiusY: 5.5,
                };
                rt.DrawRoundedRectangle(&band, brush, 1.35, None);
                let lcup = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 1.5,
                        top: y + 8.0,
                        right: x + 5.0,
                        bottom: y + 14.0,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                let rcup = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 11.0,
                        top: y + 8.0,
                        right: x + 14.5,
                        bottom: y + 14.0,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                rt.FillRoundedRectangle(&lcup, brush);
                rt.FillRoundedRectangle(&rcup, brush);
            }
        }
    }
}

unsafe fn draw_refresh_icon(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    cy: f32,
    brush: &ID2D1SolidColorBrush,
) {
    // SAFETY: Vẽ vòng tròn làm mới + mũi tên gọn bằng đường gấp khúc Direct2D.
    unsafe {
        let r = 5.0;
        let ring = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx - r,
                top: cy - r,
                right: cx + r,
                bottom: cy + r,
            },
            radiusX: r,
            radiusY: r,
        };
        rt.DrawRoundedRectangle(&ring, brush, 1.4, None);
        // Mũi tên nhỏ phía trên phải
        rt.DrawLine(
            Vector2::new(cx + 2.5, cy - 5.8),
            Vector2::new(cx + 5.2, cy - 2.6),
            brush,
            1.4,
            None,
        );
        rt.DrawLine(
            Vector2::new(cx + 1.8, cy - 2.4),
            Vector2::new(cx + 5.2, cy - 2.6),
            brush,
            1.4,
            None,
        );
    }
}

unsafe fn draw_mic_icon(
    rt: &ID2D1HwndRenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
) {
    // SAFETY: Vẽ biểu tượng micro tối giản.
    unsafe {
        let cap = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x + 4.5,
                top: y + 1.5,
                right: x + 9.5,
                bottom: y + 8.5,
            },
            radiusX: 2.5,
            radiusY: 2.5,
        };
        rt.DrawRoundedRectangle(&cap, brush, 1.3, None);
        rt.DrawLine(
            Vector2::new(x + 7.0, y + 10.5),
            Vector2::new(x + 7.0, y + 13.0),
            brush,
            1.3,
            None,
        );
        rt.DrawLine(
            Vector2::new(x + 4.5, y + 13.0),
            Vector2::new(x + 9.5, y + 13.0),
            brush,
            1.3,
            None,
        );
    }
}

unsafe fn draw_check_icon(
    rt: &ID2D1HwndRenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
) {
    // SAFETY: Vẽ dấu tích vector sắc nét.
    unsafe {
        rt.DrawLine(
            Vector2::new(x, y + 4.0),
            Vector2::new(x + 3.2, y + 7.2),
            brush,
            1.7,
            None,
        );
        rt.DrawLine(
            Vector2::new(x + 3.2, y + 7.2),
            Vector2::new(x + 9.2, y + 1.2),
            brush,
            1.7,
            None,
        );
    }
}

struct PopupInner {
    controller: Arc<AppController>,
    d2d: ID2D1Factory,
    fmt_title: IDWriteTextFormat,
    fmt_bold: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_tiny: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    layout: Layout,
    hover_idx: Option<usize>,
    dark: bool,
    last_hide: Option<Instant>,
    dragging_hue: bool,
    drag_hue_deg: Option<f32>,
    last_sent_rgb: Option<(u8, u8, u8)>,
    last_hue_send: Option<Instant>,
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

        let make_fmt = |size: f32, weight| -> Result<IDWriteTextFormat, String> {
            let font = wide("Segoe UI Variable Text");
            let locale = wide("vi-VN");
            // SAFETY: Chuỗi wide kết thúc bằng 0; DirectWrite tự fallback sang Segoe UI nếu thiếu Variable font.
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
            // SAFETY: Canh giữa dọc và không xuống dòng.
            unsafe {
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
            Ok(fmt)
        };

        let fmt_title = make_fmt(14.5, DWRITE_FONT_WEIGHT_BOLD)?;
        let fmt_bold = make_fmt(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let fmt_body = make_fmt(12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let fmt_small = make_fmt(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let fmt_tiny = make_fmt(10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let snap = controller.snapshot();
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);

        Ok(Self {
            controller,
            d2d,
            fmt_title,
            fmt_bold,
            fmt_body,
            fmt_small,
            fmt_tiny,
            target: None,
            layout,
            hover_idx: None,
            dark: is_dark_mode(),
            last_hide: None,
            dragging_hue: false,
            drag_hue_deg: None,
            last_sent_rgb: None,
            last_hue_send: None,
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
        let now_dark = is_dark_mode();
        if now_dark != self.dark {
            self.dark = now_dark;
            let dark_val: i32 = i32::from(self.dark);
            // SAFETY: Đồng bộ dark mode khung DWM khi người dùng đổi theme Windows.
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    std::ptr::from_ref(&dark_val).cast(),
                    size_of_val(&dark_val) as u32,
                );
            }
        }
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

        // SAFETY: Mọi lời gọi vẽ Direct2D nằm trong cặp BeginDraw / EndDraw trên luồng STA.
        unsafe {
            rt.SetDpi(dpi, dpi);
            rt.BeginDraw();
            rt.Clear(Some(&pal.canvas));

            let Ok(br_card) = rt.CreateSolidColorBrush(&pal.card, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_border) = rt.CreateSolidColorBrush(&pal.card_border, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_outer) = rt.CreateSolidColorBrush(&pal.outer_border, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_pill) = rt.CreateSolidColorBrush(&pal.pill, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_hover) = rt.CreateSolidColorBrush(&pal.pill_hover, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_track) = rt.CreateSolidColorBrush(&pal.track, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_accent) = rt.CreateSolidColorBrush(&pal.accent, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_accent_soft) = rt.CreateSolidColorBrush(&pal.accent_soft, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_accent_border) = rt.CreateSolidColorBrush(&pal.accent_border, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_green) = rt.CreateSolidColorBrush(&pal.green, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_green_soft) = rt.CreateSolidColorBrush(&pal.green_soft, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_text) = rt.CreateSolidColorBrush(&pal.text, None) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(br_muted) = rt.CreateSolidColorBrush(&pal.muted, None) else {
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
                             brush: &ID2D1SolidColorBrush,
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

            // Header title
            draw_text(
                "cuagear",
                &self.fmt_title,
                D2D_RECT_F {
                    left: 16.0,
                    top: 10.0,
                    right: 140.0,
                    bottom: 38.0,
                },
                &br_text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );

            // Device cards
            if self.layout.device_rows.is_empty() {
                draw_text(
                    "Chưa thấy thiết bị pin đang kết nối",
                    &self.fmt_body,
                    D2D_RECT_F {
                        left: 16.0,
                        top: 52.0,
                        right: POPUP_WIDTH_DIP - 16.0,
                        bottom: 76.0,
                    },
                    &br_muted,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
            }

            for row in &self.layout.device_rows {
                let d = &row.device;
                let sleeping = d.power == PowerState::Sleep;
                let card_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 14.0,
                        top: row.y,
                        right: POPUP_WIDTH_DIP - 14.0,
                        bottom: row.card_bottom,
                    },
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                rt.FillRoundedRectangle(&card_rr, &br_card);
                let border_brush = if row.is_pinned {
                    &br_accent_border
                } else {
                    &br_border
                };
                rt.DrawRoundedRectangle(&card_rr, border_brush, 1.0, None);

                // Subtle hover highlight on clickable device header
                let header_hovered = self.hover_idx.is_some_and(|i| {
                    matches!(
                        &self.layout.hits[i].action,
                        PopupAction::ToggleTrayPin(id) if id == &d.id
                    )
                });
                if header_hovered {
                    let h_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 17.0,
                            top: row.y + 3.0,
                            right: POPUP_WIDTH_DIP - 17.0,
                            bottom: row.y + 30.0,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    rt.FillRoundedRectangle(&h_rr, &br_accent_soft);
                }

                // Vector device icon
                let icon_brush = if sleeping {
                    &br_muted
                } else if row.is_pinned {
                    &br_accent
                } else {
                    &br_text
                };
                draw_device_icon(&rt, d.kind, 24.0, row.y + 9.0, icon_brush);

                // Device name + right-aligned badges (status Sạc/Đầy/Ngủ ALWAYS visible even when pinned!)
                let name_brush = if sleeping { &br_muted } else { &br_text };
                let right_edge = if row.has_bt_btn {
                    POPUP_WIDTH_DIP - 84.0
                } else {
                    POPUP_WIDTH_DIP - 24.0
                };

                let mut badge_cursor = right_edge - 40.0;
                let power_badge: Option<(&str, f32, bool)> = match d.power {
                    PowerState::Charging => Some(("⚡ Sạc", 44.0, true)),
                    PowerState::Full => Some(("Đầy", 36.0, true)),
                    PowerState::Sleep => Some(("Ngủ", 36.0, false)),
                    _ => None,
                };
                if let Some((txt, bw, is_green)) = power_badge {
                    let bl = badge_cursor - bw;
                    let b_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bl,
                            top: row.y + 8.5,
                            right: badge_cursor,
                            bottom: row.y + 25.5,
                        },
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    let (bg_b, fg_b) = if is_green {
                        (&br_green_soft, &br_green)
                    } else {
                        (&br_pill, &br_muted)
                    };
                    rt.FillRoundedRectangle(&b_rr, bg_b);
                    draw_text(
                        txt,
                        &self.fmt_tiny,
                        b_rr.rect,
                        fg_b,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                    badge_cursor = bl - 4.0;
                }

                if row.is_pinned {
                    let bw = 36.0;
                    let bl = badge_cursor - bw;
                    let b_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bl,
                            top: row.y + 8.5,
                            right: badge_cursor,
                            bottom: row.y + 25.5,
                        },
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    rt.FillRoundedRectangle(&b_rr, &br_accent_soft);
                    draw_text(
                        "Ghim",
                        &self.fmt_tiny,
                        b_rr.rect,
                        &br_accent,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                    badge_cursor = bl - 4.0;
                }

                draw_text(
                    &d.name,
                    &self.fmt_bold,
                    D2D_RECT_F {
                        left: 46.0,
                        top: row.y + 6.0,
                        right: (badge_cursor - 2.0).max(90.0),
                        bottom: row.y + 28.0,
                    },
                    name_brush,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );

                // Percentage numeral
                let pct_label = match d.percent {
                    Some(p) => format!("{p}%"),
                    None => "--".into(),
                };
                draw_text(
                    &pct_label,
                    &self.fmt_bold,
                    D2D_RECT_F {
                        left: right_edge - 42.0,
                        top: row.y + 6.0,
                        right: right_edge,
                        bottom: row.y + 28.0,
                    },
                    if matches!(d.power, PowerState::Charging | PowerState::Full) {
                        &br_green
                    } else {
                        name_brush
                    },
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );

                // Slim battery bar (4px height, crisp rounded caps)
                let bar_y = row.y + 33.0;
                let bar_l = 24.0;
                let bar_r = POPUP_WIDTH_DIP - 24.0;
                let bar_w = bar_r - bar_l;
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar_l,
                            top: bar_y,
                            right: bar_r,
                            bottom: bar_y + 4.5,
                        },
                        radiusX: 2.25,
                        radiusY: 2.25,
                    },
                    &br_bar_bg,
                );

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
                        let fill_w = (bar_w * (p.min(100) as f32 / 100.0)).max(5.0);
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: bar_l,
                                    top: bar_y,
                                    right: bar_l + fill_w,
                                    bottom: bar_y + 4.5,
                                },
                                radiusX: 2.25,
                                radiusY: 2.25,
                            },
                            &br_fill,
                        );
                    }
                }

                // AirPods L / R / Hộp detail pills inside card
                if let (Some(ap_y), Some(ap)) = (row.airpods_row_y, &d.airpods) {
                    let pills = [
                        ("L", ap.left, ap.charging_left),
                        ("R", ap.right, ap.charging_right),
                        ("Hộp", ap.case, ap.charging_case),
                    ];
                    let total_w = POPUP_WIDTH_DIP - 48.0;
                    let gap = 6.0;
                    let pw = (total_w - gap * 2.0) / 3.0;
                    for (i, (label, pct, chg)) in pills.iter().enumerate() {
                        let pl = 24.0 + i as f32 * (pw + gap);
                        let pr = pl + pw;
                        let p_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: pl,
                                top: ap_y,
                                right: pr,
                                bottom: ap_y + 20.0,
                            },
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        let bg = if *chg { &br_green_soft } else { &br_track };
                        rt.FillRoundedRectangle(&p_rr, bg);
                        let txt = match pct {
                            Some(v) if *chg => format!("{label} ⚡{v}%"),
                            Some(v) => format!("{label} {v}%"),
                            None => format!("{label} --"),
                        };
                        draw_text(
                            &txt,
                            &self.fmt_tiny,
                            p_rr.rect,
                            if *chg {
                                &br_green
                            } else if pct.is_some() {
                                &br_text
                            } else {
                                &br_muted
                            },
                            DWRITE_TEXT_ALIGNMENT_CENTER,
                        );
                    }
                }

                // Segmented DPI track inside card
                if let Some((tl, tt, tr, tb)) = row.dpi_track {
                    draw_text(
                        "DPI",
                        &self.fmt_tiny,
                        D2D_RECT_F {
                            left: 24.0,
                            top: tt,
                            right: tl - 4.0,
                            bottom: tb,
                        },
                        &br_muted,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    let tr_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: tl,
                            top: tt,
                            right: tr,
                            bottom: tb,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    rt.FillRoundedRectangle(&tr_rr, &br_track);
                }

                // LED row label inside G703 card
                if let Some(ly) = row.led_row_y {
                    draw_text(
                        "LED",
                        &self.fmt_tiny,
                        D2D_RECT_F {
                            left: 24.0,
                            top: ly,
                            right: 54.0,
                            bottom: ly + 20.0,
                        },
                        &br_muted,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                }
            }

            // Audio section header & grouped container card
            draw_text(
                "Âm thanh",
                &self.fmt_small,
                D2D_RECT_F {
                    left: 16.0,
                    top: self.layout.audio_header_y,
                    right: 180.0,
                    bottom: self.layout.audio_header_y + 18.0,
                },
                &br_muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            if let Some((al, at, ar, ab)) = self.layout.audio_card_rect {
                let a_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: al,
                        top: at,
                        right: ar,
                        bottom: ab,
                    },
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                rt.FillRoundedRectangle(&a_rr, &br_card);
                rt.DrawRoundedRectangle(&a_rr, &br_border, 1.0, None);
            }

            // Interactive controls
            for (idx, hit) in self.layout.hits.iter().enumerate() {
                let (l, t, r, b) = hit.rect;
                let hovered = self.hover_idx == Some(idx);

                match &hit.action {
                    PopupAction::ToggleTrayPin(_) => {
                        // Đã vẽ hiệu ứng hover trong vòng lặp device card
                    }
                    PopupAction::ToggleBtRadio => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 12.0,
                            radiusY: 12.0,
                        };
                        let bg = if hit.active {
                            &br_accent_soft
                        } else if hovered {
                            &br_hover
                        } else {
                            &br_card
                        };
                        rt.FillRoundedRectangle(&rr, bg);
                        rt.DrawRoundedRectangle(
                            &rr,
                            if hit.active { &br_accent_border } else { &br_border },
                            1.0,
                            None,
                        );
                        // Status dot
                        let dot_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: l + 9.0,
                                top: (t + b) / 2.0 - 3.0,
                                right: l + 15.0,
                                bottom: (t + b) / 2.0 + 3.0,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        rt.FillRoundedRectangle(&dot_rr, if hit.active { &br_accent } else { &br_muted });
                        draw_text(
                            &hit.label,
                            &self.fmt_small,
                            D2D_RECT_F { left: l + 19.0, top: t, right: r - 6.0, bottom: b },
                            if hit.active { &br_accent } else { &br_text },
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        );
                    }
                    PopupAction::Refresh => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 12.0,
                            radiusY: 12.0,
                        };
                        rt.FillRoundedRectangle(&rr, if hovered { &br_hover } else { &br_card });
                        rt.DrawRoundedRectangle(&rr, &br_border, 1.0, None);
                        draw_refresh_icon(&rt, (l + r) / 2.0, (t + b) / 2.0, &br_text);
                    }
                    PopupAction::SetG703Dpi(_) => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 5.5,
                            radiusY: 5.5,
                        };
                        if hit.active {
                            rt.FillRoundedRectangle(&rr, &br_card);
                            rt.DrawRoundedRectangle(&rr, &br_accent_border, 1.0, None);
                        } else if hovered {
                            rt.FillRoundedRectangle(&rr, &br_hover);
                        }
                        draw_text(
                            &hit.label,
                            &self.fmt_small,
                            rr.rect,
                            if hit.active { &br_accent } else { &br_muted },
                            DWRITE_TEXT_ALIGNMENT_CENTER,
                        );
                    }
                    PopupAction::SetG703Led(mode) => {
                        if let G703LedMode::Fixed(cr, cg, cb) = mode {
                            let radius = (b - t) / 2.0;
                            let outer = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                                radiusX: radius,
                                radiusY: radius,
                            };
                            if hit.active {
                                rt.DrawRoundedRectangle(&outer, &br_accent, 2.0, None);
                            } else if hovered {
                                rt.DrawRoundedRectangle(&outer, &br_muted, 1.4, None);
                            } else {
                                rt.DrawRoundedRectangle(&outer, &br_border, 1.0, None);
                            }
                            let inset = if hit.active { 3.0 } else { 2.0 };
                            let inner = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: l + inset,
                                    top: t + inset,
                                    right: r - inset,
                                    bottom: b - inset,
                                },
                                radiusX: (radius - inset).max(2.0),
                                radiusY: (radius - inset).max(2.0),
                            };
                            if let Ok(br_sw) = rt.CreateSolidColorBrush(&rgba(*cr, *cg, *cb, 1.0), None) {
                                rt.FillRoundedRectangle(&inner, &br_sw);
                            }
                        } else {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                                radiusX: 6.0,
                                radiusY: 6.0,
                            };
                            let bg = if hit.active {
                                &br_accent_soft
                            } else if hovered {
                                &br_hover
                            } else {
                                &br_track
                            };
                            rt.FillRoundedRectangle(&rr, bg);
                            if hit.active {
                                rt.DrawRoundedRectangle(&rr, &br_accent_border, 1.0, None);
                            }
                            draw_text(
                                &hit.label,
                                &self.fmt_tiny,
                                rr.rect,
                                if hit.active { &br_accent } else { &br_muted },
                                DWRITE_TEXT_ALIGNMENT_CENTER,
                            );
                        }
                    }
                    PopupAction::G703HueSpectrum => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: (b - t) / 2.0,
                            radiusY: (b - t) / 2.0,
                        };
                        let stops = [
                            D2D1_GRADIENT_STOP { position: 0.0, color: rgba(255, 0, 0, 1.0) },
                            D2D1_GRADIENT_STOP { position: 1.0 / 6.0, color: rgba(255, 255, 0, 1.0) },
                            D2D1_GRADIENT_STOP { position: 2.0 / 6.0, color: rgba(0, 255, 0, 1.0) },
                            D2D1_GRADIENT_STOP { position: 3.0 / 6.0, color: rgba(0, 255, 255, 1.0) },
                            D2D1_GRADIENT_STOP { position: 4.0 / 6.0, color: rgba(0, 0, 255, 1.0) },
                            D2D1_GRADIENT_STOP { position: 5.0 / 6.0, color: rgba(255, 0, 255, 1.0) },
                            D2D1_GRADIENT_STOP { position: 1.0, color: rgba(255, 0, 0, 1.0) },
                        ];
                        if let Ok(coll) = rt.CreateGradientStopCollection(
                            &stops,
                            D2D1_GAMMA_2_2,
                            D2D1_EXTEND_MODE_CLAMP,
                        ) {
                            let gprops = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                                startPoint: Vector2 { X: l, Y: (t + b) / 2.0 },
                                endPoint: Vector2 { X: r, Y: (t + b) / 2.0 },
                            };
                            if let Ok(br_grad) = rt.CreateLinearGradientBrush(&gprops, None, &coll) {
                                rt.FillRoundedRectangle(&rr, &br_grad);
                            }
                        }
                        rt.DrawRoundedRectangle(
                            &rr,
                            if hovered || self.dragging_hue { &br_muted } else { &br_border },
                            1.0,
                            None,
                        );

                        // Chấm tròn định vị màu đang chọn ngay trên dải cầu vồng
                        let current_hue = self.drag_hue_deg.or_else(|| {
                            snap.config
                                .g703_led
                                .as_deref()
                                .and_then(G703LedMode::parse)
                                .and_then(|m| match m {
                                    G703LedMode::Fixed(cr, cg, cb) => rgb_to_hue(cr, cg, cb),
                                    _ => None,
                                })
                        });
                        if let Some(hue) = current_hue {
                            let frac = (hue / 360.0).clamp(0.0, 1.0);
                            let cx = l + 6.0 + frac * ((r - l) - 12.0).max(1.0);
                            let cy = (t + b) / 2.0;
                            let thumb_r = 6.5f32;
                            let (tr, tg, tb) = hsv_to_rgb(hue);
                            let thumb = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx - thumb_r,
                                    top: cy - thumb_r,
                                    right: cx + thumb_r,
                                    bottom: cy + thumb_r,
                                },
                                radiusX: thumb_r,
                                radiusY: thumb_r,
                            };
                            if let (Ok(br_fill), Ok(br_white), Ok(br_dark)) = (
                                rt.CreateSolidColorBrush(&rgba(tr, tg, tb, 1.0), None),
                                rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None),
                                rt.CreateSolidColorBrush(&rgba(15, 23, 42, 0.55), None),
                            ) {
                                rt.FillRoundedRectangle(&thumb, &br_fill);
                                rt.DrawRoundedRectangle(&thumb, &br_white, 2.2, None);
                                let outer_t = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cx - thumb_r - 1.0,
                                        top: cy - thumb_r - 1.0,
                                        right: cx + thumb_r + 1.0,
                                        bottom: cy + thumb_r + 1.0,
                                    },
                                    radiusX: thumb_r + 1.0,
                                    radiusY: thumb_r + 1.0,
                                };
                                rt.DrawRoundedRectangle(&outer_t, &br_dark, 0.9, None);
                            }
                        }
                    }
                    PopupAction::ToggleBtDevice { .. } => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        let bg = if hit.active {
                            &br_accent_soft
                        } else if hovered {
                            &br_hover
                        } else {
                            &br_pill
                        };
                        rt.FillRoundedRectangle(&rr, bg);
                        if hit.active {
                            rt.DrawRoundedRectangle(&rr, &br_accent_border, 1.0, None);
                        }
                        draw_text(
                            &hit.label,
                            &self.fmt_tiny,
                            rr.rect,
                            if hit.active { &br_accent } else { &br_text },
                            DWRITE_TEXT_ALIGNMENT_CENTER,
                        );
                    }
                    PopupAction::SetAudioOutput(_) => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 7.0,
                            radiusY: 7.0,
                        };
                        if hit.active {
                            rt.FillRoundedRectangle(&rr, &br_accent_soft);
                        } else if hovered {
                            rt.FillRoundedRectangle(&rr, &br_pill);
                        }
                        // Radio dot on left
                        let cy = (t + b) / 2.0;
                        let dot_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: l + 10.0,
                                top: cy - 3.5,
                                right: l + 17.0,
                                bottom: cy + 3.5,
                            },
                            radiusX: 3.5,
                            radiusY: 3.5,
                        };
                        if hit.active {
                            rt.FillRoundedRectangle(&dot_rr, &br_accent);
                            draw_check_icon(&rt, r - 18.0, cy - 4.0, &br_accent);
                        } else {
                            rt.DrawRoundedRectangle(&dot_rr, &br_muted, 1.2, None);
                        }
                        let name = short_audio_name(&hit.label);
                        draw_text(
                            &name,
                            if hit.active { &self.fmt_bold } else { &self.fmt_body },
                            D2D_RECT_F {
                                left: l + 25.0,
                                top: t,
                                right: r - 24.0,
                                bottom: b,
                            },
                            if hit.active { &br_accent } else { &br_text },
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        );
                    }
                    PopupAction::SetAudioInput(_) => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        rt.FillRoundedRectangle(&rr, if hovered { &br_hover } else { &br_card });
                        rt.DrawRoundedRectangle(&rr, &br_border, 1.0, None);
                        draw_mic_icon(&rt, l + 7.0, (t + b) / 2.0 - 7.0, &br_muted);
                        draw_text(
                            &hit.label,
                            &self.fmt_small,
                            D2D_RECT_F { left: l + 24.0, top: t, right: r - 8.0, bottom: b },
                            &br_text,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        );
                    }
                    PopupAction::ToggleHfpGuard => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        let bg = if hit.active {
                            &br_green_soft
                        } else if hovered {
                            &br_hover
                        } else {
                            &br_card
                        };
                        rt.FillRoundedRectangle(&rr, bg);
                        rt.DrawRoundedRectangle(
                            &rr,
                            if hit.active { &br_green } else { &br_border },
                            1.0,
                            None,
                        );
                        let cy = (t + b) / 2.0;
                        let dot_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: l + 10.0,
                                top: cy - 3.0,
                                right: l + 16.0,
                                bottom: cy + 3.0,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        rt.FillRoundedRectangle(&dot_rr, if hit.active { &br_green } else { &br_muted });
                        draw_text(
                            &hit.label,
                            &self.fmt_small,
                            D2D_RECT_F { left: l + 20.0, top: t, right: r - 6.0, bottom: b },
                            if hit.active { &br_green } else { &br_muted },
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        );
                    }
                }
            }

            // Hairline outer popup frame
            let outer = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: POPUP_WIDTH_DIP - 0.5,
                    bottom: self.layout.height - 0.5,
                },
                radiusX: 8.0,
                radiusY: 8.0,
            };
            rt.DrawRoundedRectangle(&outer, &br_outer, 1.0, None);

            if rt.EndDraw(None, None).is_err() {
                self.target = None;
            }
        }
    }

    fn hit_test(&self, dip_x: f32, dip_y: f32) -> Option<usize> {
        // Kiểm tra ngược để nút con (như "Ngắt") ưu tiên hơn vùng pin nếu trùng.
        self.layout.hits.iter().rposition(|h| {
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
            PopupAction::ToggleTrayPin(id) => WorkerCmd::ToggleTrayPin(id.clone()),
            PopupAction::SetG703Dpi(d) => WorkerCmd::SetG703Dpi(*d),
            PopupAction::SetG703Led(m) => WorkerCmd::SetG703Led(*m),
            PopupAction::G703HueSpectrum => return,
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

fn hsv_to_rgb(hue_deg: f32) -> (u8, u8, u8) {
    let h = hue_deg.rem_euclid(360.0) / 60.0;
    let sector = h.floor() as i32;
    let f = h - h.floor();
    let up = (f * 255.0).round() as u8;
    let down = ((1.0 - f) * 255.0).round() as u8;
    match sector {
        0 => (255, up, 0),
        1 => (down, 255, 0),
        2 => (0, 255, up),
        3 => (0, down, 255),
        4 => (up, 0, 255),
        _ => (255, 0, down),
    }
}

fn rgb_to_hue(r: u8, g: u8, b: u8) -> Option<f32> {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    if delta < 0.05 {
        return None;
    }
    let h = if (max - rf).abs() < f32::EPSILON {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() < f32::EPSILON {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    Some(h.rem_euclid(360.0))
}

fn hue_from_dip_x(dip_x: f32, rect: (f32, f32, f32, f32)) -> f32 {
    let (l, _, r, _) = rect;
    let span = ((r - l) - 12.0).max(1.0);
    let frac = ((dip_x - (l + 6.0)) / span).clamp(0.0, 1.0);
    // Giữ dưới 359.0 để đầu phải màu đỏ không bị vòng về 0 làm giật thumb
    frac * 359.0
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
                348,
                280,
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
        // Debounce 200ms khi WA_INACTIVE vừa ẩn popup lúc bấm lại vào icon tray.
        let recently_hidden = self.inner.try_borrow().ok().is_some_and(|i| {
            i.last_hide
                .is_some_and(|t| t.elapsed() < Duration::from_millis(200))
        });
        if recently_hidden {
            return;
        }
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
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            // SAFETY: Đổi tọa độ pixel sang DIP.
            let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
            let dip_x = x / scale;
            let dip_y = y / scale;
            let started_drag = cell.try_borrow_mut().ok().is_some_and(|mut inner| {
                if let Some(idx) = inner.hit_test(dip_x, dip_y)
                    && inner.layout.hits[idx].action == PopupAction::G703HueSpectrum
                {
                    let hue = hue_from_dip_x(dip_x, inner.layout.hits[idx].rect);
                    let (r, g, b) = hsv_to_rgb(hue);
                    inner.dragging_hue = true;
                    inner.drag_hue_deg = Some(hue);
                    inner.last_sent_rgb = Some((r, g, b));
                    inner.last_hue_send = Some(Instant::now());
                    inner
                        .controller
                        .send(WorkerCmd::SetG703Led(G703LedMode::Fixed(r, g, b)));
                    true
                } else {
                    false
                }
            });
            if started_drag {
                // SAFETY: Bắt chuột để kéo mượt trên thanh cầu vồng kể cả khi lệch nhẹ ra ngoài thanh.
                unsafe {
                    let _ = SetCapture(hwnd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            // SAFETY: Lấy DPI cửa sổ để đổi sang DIP.
            let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
            let dip_x = x / scale;
            let dip_y = y / scale;
            let changed = cell.try_borrow_mut().ok().is_some_and(|mut inner| {
                if inner.dragging_hue {
                    if let Some(hit) = inner
                        .layout
                        .hits
                        .iter()
                        .find(|h| h.action == PopupAction::G703HueSpectrum)
                    {
                        let hue = hue_from_dip_x(dip_x, hit.rect);
                        inner.drag_hue_deg = Some(hue);
                        let should_send = inner
                            .last_hue_send
                            .is_none_or(|t| t.elapsed() >= Duration::from_millis(80));
                        if should_send {
                            let (r, g, b) = hsv_to_rgb(hue);
                            if inner.last_sent_rgb != Some((r, g, b)) {
                                inner.last_sent_rgb = Some((r, g, b));
                                inner.last_hue_send = Some(Instant::now());
                                inner
                                    .controller
                                    .send(WorkerCmd::SetG703Led(G703LedMode::Fixed(r, g, b)));
                            }
                        }
                        return true;
                    }
                    return false;
                }
                let next = inner.hit_test(dip_x, dip_y);
                if next != inner.hover_idx {
                    inner.hover_idx = next;
                    true
                } else {
                    false
                }
            });
            if changed {
                // SAFETY: Yêu cầu vẽ lại hover / vị trí kéo màu sau khi đã nhả borrow.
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
            let dip_x = x / scale;
            let dip_y = y / scale;
            let finished_drag = cell.try_borrow_mut().ok().is_some_and(|mut inner| {
                if !inner.dragging_hue {
                    return false;
                }
                inner.dragging_hue = false;
                if let Some(hit) = inner
                    .layout
                    .hits
                    .iter()
                    .find(|h| h.action == PopupAction::G703HueSpectrum)
                {
                    let hue = hue_from_dip_x(dip_x, hit.rect);
                    let (r, g, b) = hsv_to_rgb(hue);
                    inner.drag_hue_deg = None;
                    if inner.last_sent_rgb != Some((r, g, b)) {
                        inner.last_sent_rgb = Some((r, g, b));
                        inner
                            .controller
                            .send(WorkerCmd::SetG703Led(G703LedMode::Fixed(r, g, b)));
                    }
                }
                true
            });
            if finished_drag {
                // SAFETY: Thả bắt chuột sau khi kéo xong trên thanh màu.
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if let Ok(inner) = cell.try_borrow()
                && let Some(idx) = inner.hit_test(dip_x, dip_y)
            {
                let action = inner.layout.hits[idx].action.clone();
                inner.dispatch(&action);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut inner) = cell.try_borrow_mut() {
                inner.dragging_hue = false;
                inner.drag_hue_deg = None;
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                if let Ok(mut inner) = cell.try_borrow_mut() {
                    inner.last_hide = Some(Instant::now());
                    inner.hover_idx = None;
                    inner.dragging_hue = false;
                    inner.drag_hue_deg = None;
                }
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
        WM_CLOSE => {
            if let Ok(mut inner) = cell.try_borrow_mut() {
                inner.last_hide = Some(Instant::now());
                inner.hover_idx = None;
            }
            // SAFETY: Chặn Alt+F4 hủy cửa sổ popup vĩnh viễn — chỉ ẩn đi để mở lại bình thường.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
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
                    airpods: None,
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "monsgeek-m1w".into(),
                    name: "MonsGeek M1W".into(),
                    kind: DeviceKind::Keyboard,
                    percent: Some(62),
                    power: PowerState::Discharging,
                    dpi: None,
                    airpods: None,
                    is_bluetooth: false,
                },
            ],
            ..Default::default()
        };
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);
        assert!(layout.height <= MAX_HEIGHT_DIP);
        let dpi_hits: Vec<u16> = layout
            .hits
            .iter()
            .filter_map(|h| match h.action {
                PopupAction::SetG703Dpi(d) => Some(d),
                _ => None,
            })
            .collect();
        assert_eq!(dpi_hits, vec![800, 1600, 3200]);

        let led_hits: Vec<G703LedMode> = layout
            .hits
            .iter()
            .filter_map(|h| match h.action {
                PopupAction::SetG703Led(m) => Some(m),
                _ => None,
            })
            .collect();
        assert!(led_hits.contains(&G703LedMode::Off));
        assert!(led_hits.contains(&G703LedMode::Cycle));
        assert!(led_hits.contains(&G703LedMode::Battery));
        assert!(led_hits.contains(&G703LedMode::Fixed(255, 255, 255)));
        assert!(layout
            .hits
            .iter()
            .any(|h| h.action == PopupAction::G703HueSpectrum));
        assert_eq!(hsv_to_rgb(0.0), (255, 0, 0));
        assert_eq!(hsv_to_rgb(120.0), (0, 255, 0));
        assert_eq!(hsv_to_rgb(240.0), (0, 0, 255));
        assert_eq!(rgb_to_hue(255, 255, 255), None);
        assert!((rgb_to_hue(0, 0, 255).unwrap() - 240.0).abs() < 1.0);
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
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);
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
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);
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
                    airpods: None,
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "monsgeek-m1w".into(),
                    name: "MonsGeek M1W".into(),
                    kind: DeviceKind::Keyboard,
                    percent: Some(62),
                    power: PowerState::Discharging,
                    dpi: None,
                    airpods: None,
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "bt-1".into(),
                    name: "AirPods 3".into(),
                    kind: DeviceKind::Audio,
                    percent: Some(80),
                    power: PowerState::Discharging,
                    dpi: None,
                    airpods: None,
                    is_bluetooth: true,
                },
                BatteryDevice {
                    id: "bt-2".into(),
                    name: "Sony WH".into(),
                    kind: DeviceKind::Audio,
                    percent: Some(50),
                    power: PowerState::Discharging,
                    dpi: None,
                    airpods: None,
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
        assert!((bt1_btn.rect.1 - bt1_row.y).abs() <= 10.0);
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
        let (x, y) = compute_popup_origin(Some(anchor), wa, 348, 300);
        assert_eq!(x, 1216 - 174);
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

    #[test]
    fn device_card_exposes_pin_tray_hit_region() {
        let snap = AppSnapshot {
            devices: vec![
                BatteryDevice {
                    id: "g703".into(),
                    name: "G703 LIGHTSPEED".into(),
                    kind: DeviceKind::Mouse,
                    percent: Some(94),
                    power: PowerState::Discharging,
                    dpi: None,
                    airpods: None,
                    is_bluetooth: false,
                },
                BatteryDevice {
                    id: "monsgeek-m1w".into(),
                    name: "MonsGeek M1W".into(),
                    kind: DeviceKind::Keyboard,
                    percent: Some(32),
                    power: PowerState::Sleep,
                    dpi: None,
                    airpods: None,
                    is_bluetooth: false,
                },
            ],
            ..Default::default()
        };
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);
        let pin_ids: Vec<&str> = layout
            .hits
            .iter()
            .filter_map(|h| match &h.action {
                PopupAction::ToggleTrayPin(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(pin_ids, vec!["g703", "monsgeek-m1w"]);
    }

    #[test]
    fn airpods_card_renders_lr_case_row_and_connect_button_when_disconnected() {
        let snap = AppSnapshot {
            bt_enabled: true,
            devices: vec![BatteryDevice {
                id: "bt-441B8838BE24".into(),
                name: "AirPods 3".into(),
                kind: DeviceKind::Audio,
                percent: Some(80),
                power: PowerState::Sleep,
                dpi: None,
                airpods: Some(cuagear_core::model::AirPodsBattery {
                    left: Some(90),
                    right: Some(80),
                    case: Some(50),
                    charging_left: false,
                    charging_right: false,
                    charging_case: true,
                }),
                is_bluetooth: true,
            }],
            bt_devices: vec![BluetoothDevice {
                id: "bt-441B8838BE24".into(),
                name: "AirPods - Find My".into(),
                address: 0x441B8838BE24,
                connected: false,
                battery_pct: None,
            }],
            ..Default::default()
        };
        let layout = compute_layout(&snap, POPUP_WIDTH_DIP);
        assert!(layout.device_rows[0].airpods_row_y.is_some());
        let connect_btn = layout.hits.iter().find(|h| {
            matches!(
                h.action,
                PopupAction::ToggleBtDevice {
                    address: 0x441B8838BE24,
                    connect: true,
                    ..
                }
            )
        });
        assert!(connect_btn.is_some());
        assert_eq!(connect_btn.unwrap().label, "Kết nối");
    }
}
