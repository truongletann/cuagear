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
}

pub fn summarize(devices: &[BatteryDevice], low_threshold: u8) -> TraySummary {
    let mut lowest: Option<(u8, bool)> = None;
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
            None => lowest = Some((pct, charging)),
            Some((cur_pct, _)) if pct < cur_pct => lowest = Some((pct, charging)),
            Some((cur_pct, cur_chg)) if pct == cur_pct && charging && !cur_chg => {
                lowest = Some((pct, true));
            }
            _ => {}
        }
    }

    let (percent, charging, tier) = match lowest {
        Some((pct, chg)) => {
            let tier = if pct <= low_threshold {
                BatteryTier::Low
            } else if pct <= 50 {
                BatteryTier::Medium
            } else {
                BatteryTier::Good
            };
            (Some(pct), chg, tier)
        }
        None => (None, false, BatteryTier::Idle),
    };

    let tooltip = format_tooltip(devices);
    TraySummary {
        percent,
        charging,
        tier,
        tooltip,
    }
}

fn format_tooltip(devices: &[BatteryDevice]) -> String {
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
        lines.push(format!("{}: {pct}{suffix}", d.name));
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
}
