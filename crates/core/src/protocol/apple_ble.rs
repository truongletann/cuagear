use crate::model::{AirPodsBattery, BatteryDevice, DeviceKind, PowerState};

pub const APPLE_COMPANY_ID: u16 = 0x004C;
pub const CONTINUITY_TYPE_PROXIMITY_PAIRING: u8 = 0x07;
pub const MODEL_AIRPODS_3: u16 = 0x1320;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirPodsReading {
    pub model_id: u16,
    pub model_name: &'static str,
    pub battery: AirPodsBattery,
    pub rssi: i16,
}

pub fn model_name_for(model_id: u16) -> Option<&'static str> {
    match model_id {
        0x0220 => Some("AirPods"),
        0x0F20 => Some("AirPods 2"),
        0x1320 => Some("AirPods 3"),
        0x1920 => Some("AirPods 4"),
        0x1B20 => Some("AirPods 4 ANC"),
        0x0E20 => Some("AirPods Pro"),
        0x1420 | 0x2420 => Some("AirPods Pro 2"),
        0x0A20 => Some("AirPods Max"),
        _ => None,
    }
}

fn decode_nibble(n: u8) -> Option<u8> {
    let v = n & 0x0F;
    if v <= 10 {
        Some(v * 10)
    } else {
        None
    }
}

/// Giải mã payload Apple Continuity Proximity Pairing (`Company ID 0x004C`, type `0x07`).
pub fn parse_continuity_payload(data: &[u8], rssi: i16, min_rssi: i16) -> Option<AirPodsReading> {
    if rssi < min_rssi || data.len() < 16 {
        return None;
    }
    if data[0] != CONTINUITY_TYPE_PROXIMITY_PAIRING {
        return None;
    }
    let model_id = u16::from_be_bytes([data[3], data[4]]);
    let model_name = model_name_for(model_id)?;

    let status = data[5];
    // Bit 5 (0x20) = 1 khi tai trái đang phát (curr=Left, another=Right); = 0 khi flipped (curr=Right, another=Left).
    let left_is_curr = (status & 0x20) != 0;

    let curr_bud = decode_nibble(data[6]);
    let another_bud = decode_nibble(data[6] >> 4);
    let (left, right) = if left_is_curr {
        (curr_bud, another_bud)
    } else {
        (another_bud, curr_bud)
    };

    let case = decode_nibble(data[7]);
    let chg_curr = (data[7] & 0x10) != 0;
    let chg_another = (data[7] & 0x20) != 0;
    let (charging_left, charging_right) = if left_is_curr {
        (chg_curr, chg_another)
    } else {
        (chg_another, chg_curr)
    };
    let charging_case = (data[7] & 0x40) != 0;

    Some(AirPodsReading {
        model_id,
        model_name,
        battery: AirPodsBattery {
            left,
            right,
            case,
            charging_left,
            charging_right,
            charging_case,
        },
        rssi,
    })
}

pub fn to_battery_device(
    id: &str,
    name: &str,
    reading: Option<&AirPodsReading>,
    connected: bool,
) -> BatteryDevice {
    let Some(r) = reading else {
        return BatteryDevice {
            id: id.to_string(),
            name: name.to_string(),
            kind: DeviceKind::Audio,
            percent: None,
            power: if connected {
                PowerState::Discharging
            } else {
                PowerState::Sleep
            },
            dpi: None,
            airpods: None,
            is_bluetooth: true,
        };
    };

    let b = &r.battery;
    // Tray ưu tiên min(L, R) của 2 tai nghe; chỉ dùng % hộp khi cả 2 tai đều vắng mặt.
    let percent = match (b.left, b.right) {
        (Some(l), Some(r)) => Some(l.min(r)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => b.case,
    };

    let power = if b.charging_case && b.case == Some(100) {
        PowerState::Full
    } else if connected {
        if (b.left.is_some() && b.charging_left) || (b.right.is_some() && b.charging_right) {
            PowerState::Charging
        } else {
            PowerState::Discharging
        }
    } else if b.charging_case || b.charging_left || b.charging_right {
        PowerState::Charging
    } else {
        PowerState::Sleep
    };

    BatteryDevice {
        id: id.to_string(),
        name: name.to_string(),
        kind: DeviceKind::Audio,
        percent,
        power,
        dpi: None,
        airpods: Some(b.clone()),
        is_bluetooth: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PowerState;

    fn make_payload(model_be: [u8; 2], status: u8, buds: u8, case_chg: u8) -> [u8; 27] {
        let mut p = [0u8; 27];
        p[0] = CONTINUITY_TYPE_PROXIMITY_PAIRING;
        p[1] = 0x19;
        p[2] = 0x01;
        p[3] = model_be[0];
        p[4] = model_be[1];
        p[5] = status;
        p[6] = buds;
        p[7] = case_chg;
        p
    }

    #[test]
    fn parses_airpods_3_unflipped_and_flipped_nibbles_with_charging_flags() {
        // status bit 5 (0x20) set -> left is curr (lo nibble=9 -> 90%, chg 0x10), right is another (hi=8 -> 80%)
        // case_chg: lo = 5 (50%), bit 0x40 = case charging, bit 0x10 = curr (left) charging
        let p = make_payload([0x13, 0x20], 0x20, 0x89, 0x55);
        let r = parse_continuity_payload(&p, -52, -70).unwrap();
        assert_eq!(r.model_id, MODEL_AIRPODS_3);
        assert_eq!(r.model_name, "AirPods 3");
        assert_eq!(r.battery.left, Some(90));
        assert_eq!(r.battery.right, Some(80));
        assert_eq!(r.battery.case, Some(50));
        assert!(r.battery.charging_left);
        assert!(!r.battery.charging_right);
        assert!(r.battery.charging_case);

        // status bit 5 clear (0x00) -> flipped: right is curr (lo=10 -> 100%, chg 0x10), left is another (hi=7 -> 70%)
        // case = 0x0F (unavailable)
        let pf = make_payload([0x13, 0x20], 0x00, 0x7A, 0x1F);
        let rf = parse_continuity_payload(&pf, -60, -70).unwrap();
        assert_eq!(rf.battery.left, Some(70));
        assert_eq!(rf.battery.right, Some(100));
        assert_eq!(rf.battery.case, None);
        assert!(!rf.battery.charging_left);
        assert!(rf.battery.charging_right);
        assert!(!rf.battery.charging_case);
    }

    #[test]
    fn rejects_weak_rssi_wrong_type_or_short_payload() {
        let p = make_payload([0x13, 0x20], 0x20, 0x99, 0x08);
        assert_eq!(parse_continuity_payload(&p, -82, -70), None);
        assert_eq!(parse_continuity_payload(&p[..10], -50, -70), None);
        let mut wrong = p;
        wrong[0] = 0x10;
        assert_eq!(parse_continuity_payload(&wrong, -50, -70), None);
    }

    #[test]
    fn maps_airpods_reading_to_battery_device_using_min_earbud_percent() {
        let reading = AirPodsReading {
            model_id: MODEL_AIRPODS_3,
            model_name: "AirPods 3",
            battery: AirPodsBattery {
                left: Some(90),
                right: Some(80),
                case: Some(20),
                charging_left: false,
                charging_right: false,
                charging_case: false,
            },
            rssi: -50,
        };
        let dev = to_battery_device("bt-441B8838BE24", "AirPods 3", Some(&reading), true);
        // Tray uses min(L, R) = 80%, NOT low Case 20%
        assert_eq!(dev.percent, Some(80));
        assert_eq!(dev.power, PowerState::Discharging);
        assert_eq!(dev.airpods.as_ref().unwrap().case, Some(20));

        // Disconnected in case with case charging 100% -> Full
        let full_case = AirPodsReading {
            model_id: MODEL_AIRPODS_3,
            model_name: "AirPods 3",
            battery: AirPodsBattery {
                left: Some(100),
                right: Some(100),
                case: Some(100),
                charging_left: false,
                charging_right: false,
                charging_case: true,
            },
            rssi: -48,
        };
        let dev_full = to_battery_device("bt-441B8838BE24", "AirPods 3", Some(&full_case), false);
        assert_eq!(dev_full.power, PowerState::Full);
    }
}
