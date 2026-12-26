use crate::model::{BatteryDevice, DeviceKind, PowerState};

pub const VID_ROYUAN: u16 = 0x3151;
pub const PID_M1W_DONGLE: u16 = 0x4011;
pub const USAGE_PAGE_VENDOR: u16 = 0xFFFF;
pub const USAGE_FEATURE: u16 = 0x0002;
pub const USAGE_INPUT: u16 = 0x0001;
pub const FEATURE_REPORT_LEN: usize = 65;
pub const CMD_GET_BATTERY: u8 = 0xF7;
pub const CMD_GET_USB_VERSION: u8 = 0x8F;

/// Offsets inside the 64-byte payload (excluding leading HID Report ID byte 0x00).
/// Verified against live `3151:4011` dongle captures:
/// - `payload[1]` (`buf[2]`): battery percentage `0..=100` (cached by dongle even after power-off)
/// - `payload[2]` (`buf[3]`): `0x00` when discharging/off (NOT `buf[4]` which stays `0x01` while off)
pub const OFF_LEVEL: usize = 1;
pub const OFF_CHARGING: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonsgeekBattery {
    pub percent: u8,
    pub charging: bool,
    pub online: bool,
}

fn build_cmd_feature_request(cmd: u8) -> [u8; FEATURE_REPORT_LEN] {
    let mut buf = [0u8; FEATURE_REPORT_LEN];
    buf[0] = 0x00;
    buf[1] = cmd;
    let sum: u8 = buf[1..8].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    buf[8] = 255u8.wrapping_sub(sum);
    buf
}

pub fn build_battery_feature_request() -> [u8; FEATURE_REPORT_LEN] {
    build_cmd_feature_request(CMD_GET_BATTERY)
}

pub fn build_ping_feature_request() -> [u8; FEATURE_REPORT_LEN] {
    build_cmd_feature_request(CMD_GET_USB_VERSION)
}

pub fn is_ping_alive(buf: &[u8]) -> bool {
    let payload = if buf.len() >= FEATURE_REPORT_LEN {
        &buf[1..FEATURE_REPORT_LEN]
    } else if buf.len() >= 2 {
        buf
    } else {
        return false;
    };
    payload[0] == CMD_GET_USB_VERSION
}

pub fn parse_battery_feature_response(buf: &[u8]) -> Option<MonsgeekBattery> {
    let payload = if buf.len() >= FEATURE_REPORT_LEN {
        &buf[1..FEATURE_REPORT_LEN]
    } else if buf.len() >= 8 {
        buf
    } else {
        return None;
    };

    if payload.iter().all(|&b| b == 0) {
        return None;
    }

    let level = payload[OFF_LEVEL];
    let online = (1..=100).contains(&level);
    let charging = online && payload[OFF_CHARGING] == 1;

    if level > 100 {
        return None;
    }

    Some(MonsgeekBattery {
        percent: level,
        charging,
        online,
    })
}

pub fn to_battery_device(
    reading: Option<MonsgeekBattery>,
    cached_pct: Option<u8>,
) -> BatteryDevice {
    let (percent, power) = match reading {
        Some(r) if r.online => {
            let power = if r.charging && r.percent >= 100 {
                PowerState::Full
            } else if r.charging {
                PowerState::Charging
            } else {
                PowerState::Discharging
            };
            (Some(r.percent), power)
        }
        Some(r) => {
            let pct = (r.percent > 0).then_some(r.percent).or(cached_pct);
            (pct, PowerState::Sleep)
        }
        None => (cached_pct, PowerState::Sleep),
    };

    BatteryDevice {
        id: "monsgeek-m1w".to_string(),
        name: "MonsGeek M1W".to_string(),
        kind: DeviceKind::Keyboard,
        percent,
        power,
        dpi: None,
        airpods: None,
        is_bluetooth: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeviceKind;

    #[test]
    fn builds_65_byte_feature_request_with_bit7_checksum() {
        let req = build_battery_feature_request();
        assert_eq!(req.len(), FEATURE_REPORT_LEN);
        assert_eq!(req[0], 0x00);
        assert_eq!(req[1], CMD_GET_BATTERY);
        assert_eq!(req[8], 255u8.wrapping_sub(CMD_GET_BATTERY));
    }

    #[test]
    fn parses_online_discharging_charging_full_and_sleeping_responses() {
        // 65-byte buffer with leading report ID 0x00:
        // payload[0] = cmd echo or 0x00, payload[1] = battery level, payload[2] = idle/online, payload[3] = charging
        let mut resp = [0u8; 65];
        resp[1] = CMD_GET_BATTERY;
        resp[2] = 62; // percent
        resp[3] = 0x00; // discharging
        assert_eq!(
            parse_battery_feature_response(&resp),
            Some(MonsgeekBattery {
                percent: 62,
                charging: false,
                online: true,
            })
        );

        resp[2] = 100;
        resp[3] = 0x01; // charging
        assert_eq!(
            parse_battery_feature_response(&resp),
            Some(MonsgeekBattery {
                percent: 100,
                charging: true,
                online: true,
            })
        );

        // Live captured sleeping dongle response from 3151:4011
        let mut live_sleep = [0u8; 65];
        live_sleep[4] = 0x01;
        live_sleep[5] = 0x01;
        live_sleep[6] = 0x01;
        assert_eq!(
            parse_battery_feature_response(&live_sleep),
            Some(MonsgeekBattery {
                percent: 0,
                charging: false,
                online: false,
            })
        );

        // Live captured response after turning M1W OFF: dongle caches 0x20 (32%) and buf[4..=7]=1,
        // NOT charging!
        let mut live_off_cached = [0u8; 65];
        live_off_cached[2] = 0x20;
        live_off_cached[4] = 0x01;
        live_off_cached[5] = 0x01;
        live_off_cached[6] = 0x01;
        live_off_cached[7] = 0x01;
        let parsed_off = parse_battery_feature_response(&live_off_cached).unwrap();
        assert_eq!(parsed_off.percent, 32);
        assert!(!parsed_off.charging);

        // Short / all-zero rejected
        assert_eq!(parse_battery_feature_response(&[0u8; 4]), None);
        assert_eq!(parse_battery_feature_response(&[0u8; 65]), None);
    }

    #[test]
    fn ping_request_and_response_detects_awake_vs_turned_off() {
        let req = build_ping_feature_request();
        assert_eq!(req[0], 0x00);
        assert_eq!(req[1], CMD_GET_USB_VERSION);
        assert_eq!(req[8], 255u8.wrapping_sub(CMD_GET_USB_VERSION));

        let mut awake = [0u8; 65];
        awake[1] = CMD_GET_USB_VERSION;
        assert!(is_ping_alive(&awake));

        let mut off_cached = [0u8; 65];
        off_cached[2] = 0x20;
        off_cached[4] = 0x01;
        assert!(!is_ping_alive(&off_cached));

        // When ping fails while dongle still caches 32%, device must be Sleep preserving 32%
        let dev = to_battery_device(
            Some(MonsgeekBattery {
                percent: 32,
                charging: false,
                online: false,
            }),
            None,
        );
        assert_eq!(dev.power, PowerState::Sleep);
        assert_eq!(dev.percent, Some(32));
    }

    #[test]
    fn maps_charging_100_to_full_and_offline_to_sleep() {
        let full = to_battery_device(
            Some(MonsgeekBattery {
                percent: 100,
                charging: true,
                online: true,
            }),
            Some(95),
        );
        assert_eq!(full.id, "monsgeek-m1w");
        assert_eq!(full.name, "MonsGeek M1W");
        assert_eq!(full.kind, DeviceKind::Keyboard);
        assert_eq!(full.power, PowerState::Full);
        assert_eq!(full.percent, Some(100));

        let sleeping = to_battery_device(
            Some(MonsgeekBattery {
                percent: 0,
                charging: false,
                online: false,
            }),
            Some(62),
        );
        assert_eq!(sleeping.power, PowerState::Sleep);
        assert_eq!(sleeping.percent, Some(62));

        let timeout = to_battery_device(None, Some(62));
        assert_eq!(timeout.power, PowerState::Sleep);
        assert_eq!(timeout.percent, Some(62));
    }
}
