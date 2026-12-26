use crate::model::{BatteryDevice, PowerState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryTier {
    Good,
    Medium,
    Low,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySummary {
    pub percent: Option<u8>,
    pub charging: bool,
    pub tier: BatteryTier,
    pub tooltip: String,
    pub active_device_id: Option<String>,
}

pub fn summarize(devices: &[BatteryDevice], low_threshold: u8) -> TraySummary {
    summarize_for(devices, low_threshold, None)
}

pub fn summarize_for(
    devices: &[BatteryDevice],
    low_threshold: u8,
    pinned_device_id: Option<&str>,
) -> TraySummary {
    let chosen: Option<(&BatteryDevice, u8, bool)> = if let Some(pin_id) = pinned_device_id {
        devices.iter().find(|d| d.id == pin_id).and_then(|d| {
            if matches!(
                d.power,
                PowerState::Discharging | PowerState::Charging | PowerState::Full
            ) {
                d.percent.map(|p| (d, p, d.power == PowerState::Charging))
            } else {
                None
            }
        })
    } else {
        let mut lowest: Option<(&BatteryDevice, u8, bool)> = None;
        for d in devices {
            if !matches!(
                d.power,
                PowerState::Discharging | PowerState::Charging | PowerState::Full
            ) {
                continue;
            }
            let Some(pct) = d.percent else { continue };
            let charging = d.power == PowerState::Charging;
            match lowest {
                None => lowest = Some((d, pct, charging)),
                Some((_, cur_pct, _)) if pct < cur_pct => lowest = Some((d, pct, charging)),
                Some((_, cur_pct, cur_chg)) if pct == cur_pct && charging && !cur_chg => {
                    lowest = Some((d, pct, true));
                }
                _ => {}
            }
        }
        lowest
    };

    let (percent, charging, tier, active_device_id) = match chosen {
        Some((d, pct, chg)) => {
            let tier = if pct <= low_threshold {
                BatteryTier::Low
            } else if pct <= 50 {
                BatteryTier::Medium
            } else {
                BatteryTier::Good
            };
            (Some(pct), chg, tier, Some(d.id.clone()))
        }
        None => (None, false, BatteryTier::Idle, None),
    };

    let tooltip = format_tooltip(devices, pinned_device_id);
    TraySummary {
        percent,
        charging,
        tier,
        tooltip,
        active_device_id,
    }
}

fn format_tooltip(devices: &[BatteryDevice], pinned_device_id: Option<&str>) -> String {
    let mut lines = vec!["cuagear".to_string()];
    for d in devices {
        if d.power == PowerState::Disconnected {
            continue;
        }
        let pct = d
            .percent
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "--".to_string());
        let suffix = match d.power {
            PowerState::Charging => " (sạc)",
            PowerState::Full => " (đầy)",
            PowerState::Sleep => " (ngủ)",
            PowerState::Discharging | PowerState::Disconnected => "",
        };
        let pin = if pinned_device_id == Some(d.id.as_str()) {
            " ★"
        } else {
            ""
        };
        let dev_line = if let Some(ref ap) = d.airpods {
            let fmt_part = |label: &str, pct: Option<u8>, chg: bool| -> Option<String> {
                let p = pct?;
                let bolt = if chg { "⚡" } else { "" };
                Some(format!("{label} {bolt}{p}%"))
            };
            let parts: Vec<String> = [
                fmt_part("L", ap.left, ap.charging_left),
                fmt_part("R", ap.right, ap.charging_right),
                fmt_part("Hộp", ap.case, ap.charging_case),
            ]
            .into_iter()
            .flatten()
            .collect();
            if parts.is_empty() {
                format!("{}: {pct}{suffix}{pin}", d.name)
            } else {
                format!("{}: {}{pin}", d.name, parts.join(" · "))
            }
        } else {
            format!("{}: {pct}{suffix}{pin}", d.name)
        };
        lines.push(dev_line);
    }
    let full = lines.join("\n");
    truncate_utf16(&full, 127)
}

fn truncate_utf16(s: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut units = 0usize;
    for ch in s.chars() {
        let len = ch.len_utf16();
        if units + len > max_units {
            break;
        }
        out.push(ch);
        units += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BatteryDevice, DeviceKind, PowerState};

    fn dev(name: &str, pct: Option<u8>, power: PowerState) -> BatteryDevice {
        BatteryDevice {
            id: name.into(),
            name: name.into(),
            kind: DeviceKind::Mouse,
            percent: pct,
            power,
            dpi: None,
            airpods: None,
            is_bluetooth: false,
        }
    }

    #[test]
    fn picks_lowest_active_and_ignores_sleep_and_disconnected() {
        let s = summarize(
            &[
                dev("G703", Some(84), PowerState::Charging),
                dev("M1W", Some(18), PowerState::Sleep),
                dev("BT", Some(45), PowerState::Discharging),
                dev("Old", Some(5), PowerState::Disconnected),
            ],
            20,
        );
        assert_eq!(s.percent, Some(45));
        assert!(!s.charging);
        assert_eq!(s.tier, BatteryTier::Medium);
        assert!(s.tooltip.contains("M1W") && s.tooltip.contains("18%"));
    }

    #[test]
    fn all_sleeping_yields_idle_tier_with_cached_tooltip() {
        let s = summarize(&[dev("G703", Some(70), PowerState::Sleep)], 20);
        assert_eq!(s.percent, None);
        assert_eq!(s.tier, BatteryTier::Idle);
        assert!(s.tooltip.contains("G703") && s.tooltip.contains("70%"));
    }

    #[test]
    fn lowest_charging_sets_charging_flag_and_low_tier_threshold() {
        let s = summarize(
            &[
                dev("G703", Some(20), PowerState::Charging),
                dev("M1W", Some(60), PowerState::Discharging),
            ],
            20,
        );
        assert_eq!(s.percent, Some(20));
        assert!(s.charging);
        assert_eq!(s.tier, BatteryTier::Low);
    }

    #[test]
    fn full_charge_is_good_tier_without_charging_bolt() {
        let s = summarize(&[dev("G703", Some(100), PowerState::Full)], 20);
        assert_eq!(s.percent, Some(100));
        assert!(!s.charging);
        assert_eq!(s.tier, BatteryTier::Good);
    }

    #[test]
    fn summarize_for_pinned_device_overrides_lowest_active() {
        let devices = [
            dev("g703", Some(94), PowerState::Discharging),
            dev("monsgeek-m1w", Some(32), PowerState::Discharging),
        ];
        // Auto picks lowest (32%)
        assert_eq!(summarize_for(&devices, 20, None).percent, Some(32));
        // Pinning g703 shows 94% Good
        let pinned = summarize_for(&devices, 20, Some("g703"));
        assert_eq!(pinned.percent, Some(94));
        assert_eq!(pinned.tier, BatteryTier::Good);
        assert_eq!(pinned.active_device_id.as_deref(), Some("g703"));

        // Pinning a sleeping device shows Idle (does not silently jump to G703)
        let sleeping = [
            dev("g703", Some(94), PowerState::Discharging),
            dev("monsgeek-m1w", Some(32), PowerState::Sleep),
        ];
        let pinned_sleep = summarize_for(&sleeping, 20, Some("monsgeek-m1w"));
        assert_eq!(pinned_sleep.percent, None);
        assert_eq!(pinned_sleep.tier, BatteryTier::Idle);
    }
}
