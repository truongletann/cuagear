use crate::model::{BatteryDevice, DeviceKind, G703LedMode, PowerState};

pub const VID_LOGITECH: u16 = 0x046D;
pub const PID_G703_WIRED: u16 = 0xC090;
pub const PID_G703_RECEIVER: u16 = 0xC539;
pub const USAGE_PAGE_HIDPP: u16 = 0xFF00;
pub const REPORT_SHORT: u8 = 0x10;
pub const REPORT_LONG: u8 = 0x11;
pub const FEAT_UNIFIED_BATTERY: u16 = 0x1004;
pub const FEAT_BATTERY_STATUS: u16 = 0x1000;
pub const FEAT_BATTERY_VOLTAGE: u16 = 0x1001;
pub const FEAT_ADJUSTABLE_DPI: u16 = 0x2201;
pub const FEAT_RGB_EFFECTS: u16 = 0x8071;
pub const FEAT_ONBOARD_PROFILES: u16 = 0x8100;
pub const SW_ID: u8 = 0x0A;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidppBattery {
    pub percent: u8,
    pub power: PowerState,
}

fn valid_hidpp_response(resp: &[u8]) -> bool {
    if resp.len() < 7 {
        return false;
    }
    if resp[0] != REPORT_SHORT && resp[0] != REPORT_LONG {
        return false;
    }
    resp[2] != 0x8F && resp[2] != 0xFF
}

pub fn build_short_request(dev_idx: u8, feat_idx: u8, func_id: u8, params: [u8; 3]) -> [u8; 7] {
    [
        REPORT_SHORT,
        dev_idx,
        feat_idx,
        ((func_id & 0x0F) << 4) | (SW_ID & 0x0F),
        params[0],
        params[1],
        params[2],
    ]
}

pub fn build_long_request(dev_idx: u8, feat_idx: u8, func_id: u8, params: [u8; 16]) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0] = REPORT_LONG;
    pkt[1] = dev_idx;
    pkt[2] = feat_idx;
    pkt[3] = ((func_id & 0x0F) << 4) | (SW_ID & 0x0F);
    pkt[4..20].copy_from_slice(&params);
    pkt
}

/// Tạo gói HID++ 2.0 `0x8071` (`RGB Effects`, func 0x01 `manageClusterEffect`) cho 1 vùng LED (0 = con lăn, 1 = logo G).
pub fn build_rgb_0x8071_set_zone(
    dev_idx: u8,
    feat_idx: u8,
    zone: u8,
    mode: G703LedMode,
) -> [u8; 20] {
    let mut p = [0u8; 16];
    p[0] = zone;
    match mode {
        G703LedMode::Off => {
            p[1] = 0x00;
            p[12] = 0x01;
        }
        G703LedMode::Fixed(r, g, b) => {
            p[1] = 0x01;
            p[2] = r;
            p[3] = g;
            p[4] = b;
            p[5] = 0x02;
            p[12] = 0x01;
        }
        G703LedMode::Breathing(r, g, b) => {
            // func0(z=0, e=3) trên G703 HERO xác nhận Breathing = 0x0A
            p[1] = 0x0A;
            p[2] = r;
            p[3] = g;
            p[4] = b;
            // Chu kỳ ~4000ms (0x0FA0), độ sáng 100% (0x64)
            p[5] = 0x0F;
            p[6] = 0xA0;
            p[8] = 0x64;
            p[12] = 0x01;
        }
        G703LedMode::Cycle => {
            // func0(z=0, e=2) trên G703 HERO xác nhận Cycle = 0x03 (min period 0x03E0)
            // Định dạng 0x8071 Cycle: p[2..7]=0, p[7..9]=period_ms BE (5000ms=0x1388), p[9]=brightness (0x64=100%)
            p[1] = 0x03;
            p[7] = 0x13;
            p[8] = 0x88;
            p[9] = 0x64;
            p[12] = 0x01;
        }
        G703LedMode::Battery => {
            // Caller nên resolve_for_battery trước; fallback xanh lá
            p[1] = 0x01;
            p[2] = 0;
            p[3] = 255;
            p[4] = 0;
            p[12] = 0x01;
        }
    }
    build_long_request(dev_idx, feat_idx, 0x01, p)
}

/// Tạo gói `0x8100` (`Onboard Profiles`, func 0x01 `setMode`): `0x02` = Host Mode, `0x01` = Onboard Mode.
pub fn build_onboard_set_mode(dev_idx: u8, feat_idx: u8, host_mode: bool) -> [u8; 7] {
    build_short_request(
        dev_idx,
        feat_idx,
        0x01,
        [if host_mode { 0x02 } else { 0x01 }, 0x00, 0x00],
    )
}

/// Tạo gói `0x8071` func 0x05 bật/tắt quyền điều khiển LED phần mềm (`[0x01, 0x03, 0x05]` = ON, `[0x01, 0x00, 0x00]` = OFF).
pub fn build_rgb_0x8071_sw_control(dev_idx: u8, feat_idx: u8, sw_on: bool) -> [u8; 7] {
    let params = if sw_on {
        [0x01, 0x03, 0x05]
    } else {
        [0x01, 0x00, 0x00]
    };
    build_short_request(dev_idx, feat_idx, 0x05, params)
}

/// Tạo gói `0x8071` func 0x08 (power/active LED state).
pub fn build_rgb_0x8071_power_state(dev_idx: u8, feat_idx: u8, active: bool) -> [u8; 7] {
    build_short_request(
        dev_idx,
        feat_idx,
        0x08,
        [0x01, if active { 0x01 } else { 0x00 }, 0x00],
    )
}

pub fn build_get_feature_index(dev_idx: u8, feature_id: u16) -> [u8; 7] {
    let [hi, lo] = feature_id.to_be_bytes();
    build_short_request(dev_idx, 0x00, 0x00, [hi, lo, 0x00])
}

pub fn parse_feature_index(resp: &[u8]) -> Option<u8> {
    if !valid_hidpp_response(resp) {
        return None;
    }
    let idx = resp[4];
    (idx != 0).then_some(idx)
}

pub fn parse_unified_battery(resp: &[u8]) -> Option<HidppBattery> {
    if !valid_hidpp_response(resp) {
        return None;
    }
    let percent = resp[4].min(100);
    let power = match resp[6] {
        0 => PowerState::Discharging,
        1 | 2 => PowerState::Charging,
        3 => PowerState::Full,
        _ => PowerState::Discharging,
    };
    Some(HidppBattery { percent, power })
}

pub fn parse_battery_status(resp: &[u8]) -> Option<HidppBattery> {
    if !valid_hidpp_response(resp) {
        return None;
    }
    let percent = resp[4].min(100);
    let power = match resp[6] {
        0 => PowerState::Discharging,
        1 | 2 | 4 => PowerState::Charging,
        3 => PowerState::Full,
        _ => PowerState::Discharging,
    };
    Some(HidppBattery { percent, power })
}

pub fn parse_battery_voltage(resp: &[u8]) -> Option<HidppBattery> {
    if !valid_hidpp_response(resp) {
        return None;
    }
    let mv = u16::from_be_bytes([resp[4], resp[5]]);
    let flags = resp[6];
    let external_power = (flags & 0x80) != 0;
    let charge_code = flags & 0x07;
    // HID++ 0x1001: bit 7 (0x80) = đang cắm nguồn; charge_code 1 = sạc đầy (0x81); bit 5 (0x20) = pin cạn (critical).
    let power = if external_power && charge_code == 1 {
        PowerState::Full
    } else if external_power {
        PowerState::Charging
    } else {
        PowerState::Discharging
    };
    let percent = match power {
        PowerState::Full => 100,
        PowerState::Charging => lipo_charging_mv_to_percent(mv),
        _ => lipo_mv_to_percent(mv),
    };
    Some(HidppBattery { percent, power })
}

fn interpolate_voltage_table(mv: u16, table: &[(u16, u8)]) -> u8 {
    if mv >= table[0].0 {
        return table[0].1;
    }
    for win in table.windows(2) {
        let (hi_v, hi_p) = win[0];
        let (lo_v, lo_p) = win[1];
        if mv >= lo_v {
            let span_v = (hi_v - lo_v) as u32;
            let span_p = (hi_p - lo_p) as u32;
            let off = (mv - lo_v) as u32;
            return (lo_p as u32 + (off * span_p) / span_v) as u8;
        }
    }
    0
}

/// Đường cong xả Li-Po 1 cell (Solaar / Linux hid-logitech-hidpp) cho trạng thái dùng pin.
fn lipo_mv_to_percent(mv: u16) -> u8 {
    const DISCHARGING_TABLE: &[(u16, u8)] = &[
        (4186, 100),
        (4067, 90),
        (3989, 80),
        (3922, 70),
        (3859, 60),
        (3811, 50),
        (3778, 40),
        (3751, 30),
        (3717, 20),
        (3671, 10),
        (3500, 0),
    ];
    interpolate_voltage_table(mv, DISCHARGING_TABLE)
}

/// Bù sụt áp nội trở khi đang sạc dòng không đổi (CC/CV) trên G703 HERO
/// (hiệu chỉnh thực tế: 3965 mV ≈ 19%, 4091 mV ≈ 62–63%, 4225 mV = 99% trước khi `flags=0x81` báo đầy 100%).
fn lipo_charging_mv_to_percent(mv: u16) -> u8 {
    const CHARGING_TABLE: &[(u16, u8)] = &[
        (4225, 99),
        (4205, 90),
        (4170, 80),
        (4128, 70),
        (4082, 60),
        (4048, 50),
        (4022, 40),
        (3998, 30),
        (3968, 20),
        (3920, 10),
        (3750, 0),
    ];
    interpolate_voltage_table(mv, CHARGING_TABLE)
}

pub fn build_get_dpi(dev_idx: u8, feat_idx: u8) -> [u8; 7] {
    build_short_request(dev_idx, feat_idx, 0x02, [0x00, 0x00, 0x00])
}

pub fn parse_current_dpi(resp: &[u8]) -> Option<u16> {
    if !valid_hidpp_response(resp) {
        return None;
    }
    let dpi = u16::from_be_bytes([resp[5], resp[6]]);
    (dpi > 0).then_some(dpi)
}

pub fn build_set_dpi(dev_idx: u8, feat_idx: u8, dpi: u16) -> [u8; 7] {
    let [hi, lo] = dpi.to_be_bytes();
    build_short_request(dev_idx, feat_idx, 0x03, [0x00, hi, lo])
}

pub fn dedup_g703(
    wired: Option<BatteryDevice>,
    receiver: Option<BatteryDevice>,
) -> Option<BatteryDevice> {
    let mut chosen = wired.or(receiver)?;
    chosen.id = "g703".to_string();
    chosen.name = "G703 LIGHTSPEED".to_string();
    chosen.kind = DeviceKind::Mouse;
    chosen.is_bluetooth = false;
    Some(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeviceKind, DpiState};

    #[test]
    fn feature_index_request_and_response() {
        let req = build_get_feature_index(0xFF, FEAT_UNIFIED_BATTERY);
        assert_eq!(req, [0x10, 0xFF, 0x00, 0x0A, 0x10, 0x04, 0x00]);
        assert_eq!(
            parse_feature_index(&[0x11, 0xFF, 0x00, 0x0A, 0x07, 0x00, 0x00]),
            Some(0x07)
        );
        assert_eq!(
            parse_feature_index(&[0x11, 0xFF, 0x00, 0x0A, 0x00, 0x00, 0x00]),
            None
        );
        assert_eq!(
            parse_feature_index(&[0x10, 0x01, 0x8F, 0x00, 0x0A, 0x09, 0x00]),
            None
        );
        assert_eq!(
            parse_feature_index(&[0x11, 0xFF, 0xFF, 0x00, 0x0A, 0x02, 0x00]),
            None
        );
    }

    #[test]
    fn parses_unified_battery_charging_full_and_discharging() {
        assert_eq!(
            parse_unified_battery(&[0x11, 0xFF, 0x07, 0x1A, 84, 0x00, 0x01]),
            Some(HidppBattery {
                percent: 84,
                power: PowerState::Charging,
            })
        );
        assert_eq!(
            parse_unified_battery(&[0x11, 0xFF, 0x07, 0x1A, 100, 0x00, 0x03]),
            Some(HidppBattery {
                percent: 100,
                power: PowerState::Full,
            })
        );
        assert_eq!(
            parse_unified_battery(&[0x11, 0x01, 0x07, 0x1A, 42, 0x00, 0x00]),
            Some(HidppBattery {
                percent: 42,
                power: PowerState::Discharging,
            })
        );
    }

    #[test]
    fn parses_battery_status_and_voltage_fallbacks() {
        assert_eq!(
            parse_battery_status(&[0x10, 0x01, 0x05, 0x0A, 65, 60, 0x00]),
            Some(HidppBattery {
                percent: 65,
                power: PowerState::Discharging,
            })
        );
        assert_eq!(
            parse_battery_status(&[0x10, 0xFF, 0x05, 0x0A, 99, 100, 0x03]),
            Some(HidppBattery {
                percent: 99,
                power: PowerState::Full,
            })
        );
        // Live G703 HERO charging capture right after plugging in at ~16%: 3965 mV (0x0F7D), flags=0x80
        // Charging curve compensates +~250mV IR rise instead of jumping to ~77%.
        let chg_low = parse_battery_voltage(&[0x11, 0xFF, 0x06, 0x0A, 0x0F, 0x7D, 0x80]).unwrap();
        assert_eq!(chg_low.power, PowerState::Charging);
        assert!((16..=22).contains(&chg_low.percent), "got {}", chg_low.percent);

        // Live G703 HERO mid-charge capture: 4091 mV (0x0FFB) charging -> ~62% (matched 63% settled after unplug)
        let chg_mid = parse_battery_voltage(&[0x11, 0xFF, 0x06, 0x0A, 0x0F, 0xFB, 0x80]).unwrap();
        assert_eq!(chg_mid.power, PowerState::Charging);
        assert!((60..=65).contains(&chg_mid.percent), "got {}", chg_mid.percent);

        // 4100 mV (0x1004) + charging bit (0x80) -> ~64% (compensated charging curve)
        let chg = parse_battery_voltage(&[0x10, 0xFF, 0x06, 0x0A, 0x10, 0x04, 0x80]).unwrap();
        assert_eq!(chg.power, PowerState::Charging);
        assert!((60..=68).contains(&chg.percent), "got {}", chg.percent);

        // 3750 mV (0x0EA6), discharging
        let dis = parse_battery_voltage(&[0x10, 0x01, 0x06, 0x0A, 0x0E, 0xA6, 0x00]).unwrap();
        assert_eq!(dis.power, PowerState::Discharging);
        assert!((20..=35).contains(&dis.percent), "got {}", dis.percent);

        // Live G703 HERO wired capture near full: 4225 mV (0x1081), flags=0x80 -> capped at 99% Charging
        let live = parse_battery_voltage(&[
            0x11, 0xFF, 0x06, 0x0A, 0x10, 0x81, 0x80, 0x00,
        ])
        .unwrap();
        assert_eq!(live.percent, 99);
        assert_eq!(live.power, PowerState::Charging);

        // flags=0x81 -> 100% Full
        let full = parse_battery_voltage(&[0x11, 0xFF, 0x06, 0x0A, 0x10, 0x83, 0x81]).unwrap();
        assert_eq!(full.percent, 100);
        assert_eq!(full.power, PowerState::Full);

        // flags=0x20 (critical bit, no external power) -> Discharging, NOT Full
        let crit = parse_battery_voltage(&[0x11, 0x01, 0x06, 0x0A, 0x0E, 0x20, 0x20]).unwrap();
        assert_eq!(crit.power, PowerState::Discharging);
    }

    #[test]
    fn dpi_get_and_set_packets() {
        assert_eq!(build_get_dpi(0xFF, 0x09), [0x10, 0xFF, 0x09, 0x2A, 0x00, 0x00, 0x00]);
        assert_eq!(
            build_set_dpi(0xFF, 0x09, 1600),
            [0x10, 0xFF, 0x09, 0x3A, 0x00, 0x06, 0x40]
        );
        assert_eq!(
            parse_current_dpi(&[0x11, 0xFF, 0x09, 0x2A, 0x00, 0x06, 0x40, 0x00]),
            Some(1600)
        );
    }

    #[test]
    fn rgb_0x8071_packets_and_battery_mode_resolution() {
        let off = build_rgb_0x8071_set_zone(0x01, 0x07, 1, G703LedMode::Off);
        assert_eq!(off[0..6], [0x11, 0x01, 0x07, 0x1A, 0x01, 0x00]);
        assert_eq!(off[16], 0x01);

        let fixed = build_rgb_0x8071_set_zone(0x01, 0x07, 0, G703LedMode::Fixed(0x25, 0x63, 0xEB));
        assert_eq!(fixed[0..9], [0x11, 0x01, 0x07, 0x1A, 0x00, 0x01, 0x25, 0x63, 0xEB]);
        assert_eq!(fixed[16], 0x01);

        let cycle = build_rgb_0x8071_set_zone(0x01, 0x07, 1, G703LedMode::Cycle);
        assert_eq!(cycle[5], 0x03);
        assert_eq!(cycle[11..14], [0x13, 0x88, 0x64]);

        assert_eq!(G703LedMode::parse("off"), Some(G703LedMode::Off));
        assert_eq!(G703LedMode::parse("cycle"), Some(G703LedMode::Cycle));
        assert_eq!(G703LedMode::parse("battery"), Some(G703LedMode::Battery));
        assert_eq!(
            G703LedMode::parse("#2563EB"),
            Some(G703LedMode::Fixed(0x25, 0x63, 0xEB))
        );
        assert_eq!(
            G703LedMode::Battery.resolve_for_battery(Some(15)),
            G703LedMode::Fixed(255, 0, 0)
        );
        assert_eq!(
            G703LedMode::Battery.resolve_for_battery(Some(80)),
            G703LedMode::Fixed(0, 255, 0)
        );
        assert_eq!(
            build_rgb_0x8071_sw_control(0x01, 0x07, true),
            [0x10, 0x01, 0x07, 0x5A, 0x01, 0x03, 0x05]
        );
        assert_eq!(
            build_rgb_0x8071_sw_control(0x01, 0x07, false),
            [0x10, 0x01, 0x07, 0x5A, 0x01, 0x00, 0x00]
        );
        assert_eq!(
            build_rgb_0x8071_power_state(0x01, 0x07, true),
            [0x10, 0x01, 0x07, 0x8A, 0x01, 0x01, 0x00]
        );
        assert_eq!(
            build_onboard_set_mode(0x01, 0x08, true),
            [0x10, 0x01, 0x08, 0x1A, 0x02, 0x00, 0x00]
        );
    }

    #[test]
    fn dedup_g703_prefers_wired_and_falls_back_to_receiver() {
        let wired = BatteryDevice {
            id: "raw-wired".into(),
            name: "raw".into(),
            kind: DeviceKind::Mouse,
            percent: Some(84),
            power: PowerState::Charging,
            dpi: Some(DpiState {
                current: 1600,
                presets: vec![800, 1600, 3200],
            }),
            airpods: None,
            is_bluetooth: false,
        };
        let receiver = BatteryDevice {
            id: "raw-rx".into(),
            name: "raw".into(),
            kind: DeviceKind::Mouse,
            percent: Some(80),
            power: PowerState::Sleep,
            dpi: None,
            airpods: None,
            is_bluetooth: false,
        };

        let merged = dedup_g703(Some(wired), Some(receiver.clone())).unwrap();
        assert_eq!(merged.id, "g703");
        assert_eq!(merged.name, "G703 LIGHTSPEED");
        assert_eq!(merged.percent, Some(84));
        assert_eq!(merged.power, PowerState::Charging);

        let fallback = dedup_g703(None, Some(receiver)).unwrap();
        assert_eq!(fallback.id, "g703");
        assert_eq!(fallback.name, "G703 LIGHTSPEED");
        assert_eq!(fallback.percent, Some(80));
        assert_eq!(fallback.power, PowerState::Sleep);
    }
}
