use std::collections::BTreeMap;

use crate::model::{BatteryDevice, PowerState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertEvent {
    LowBattery {
        device_id: String,
        device_name: String,
        percent: u8,
        threshold: u8,
        critical: bool,
    },
    FullCharge {
        device_id: String,
        device_name: String,
    },
}

#[derive(Debug, Default, Clone, Copy)]
struct DeviceAlertState {
    /// Mốc cảnh báo pin yếu thấp nhất đã báo trong chu kỳ xả hiện tại (vd: Some(20) -> Some(10) -> Some(5)).
    lowest_alerted: Option<u8>,
    full_sent: bool,
}

#[derive(Debug, Default)]
pub struct AlertEngine {
    states: BTreeMap<String, DeviceAlertState>,
}

impl AlertEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate(&mut self, devices: &[BatteryDevice], low_threshold: u8) -> Vec<AlertEvent> {
        self.evaluate_levels(devices, &[low_threshold])
    }

    pub fn evaluate_levels(
        &mut self,
        devices: &[BatteryDevice],
        levels: &[u8],
    ) -> Vec<AlertEvent> {
        let mut sorted: Vec<u8> = levels.iter().copied().filter(|&v| v > 0).collect();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        sorted.dedup();

        let mut events = Vec::new();
        for d in devices {
            // Đánh giá riêng hộp sạc AirPods (kể cả khi 2 tai đang 100% hoặc đang nằm trong hộp).
            if let Some(ap) = &d.airpods
                && let Some(case_pct) = ap.case
            {
                let case_id = format!("{}-case", d.id);
                let case_name = format!("Hộp {}", d.name);
                let case_power = if ap.charging_case {
                    if case_pct >= 100 {
                        PowerState::Full
                    } else {
                        PowerState::Charging
                    }
                } else {
                    PowerState::Discharging
                };
                self.eval_single(
                    &case_id,
                    &case_name,
                    case_pct,
                    case_power,
                    &sorted,
                    false,
                    &mut events,
                );
            }

            if matches!(d.power, PowerState::Sleep | PowerState::Disconnected) {
                continue;
            }
            let Some(pct) = d.percent else { continue };
            self.eval_single(&d.id, &d.name, pct, d.power, &sorted, true, &mut events);
        }
        events
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_single(
        &mut self,
        id: &str,
        name: &str,
        pct: u8,
        power: PowerState,
        levels_desc: &[u8],
        emit_full: bool,
        events: &mut Vec<AlertEvent>,
    ) {
        let st = self.states.entry(id.to_string()).or_default();
        match power {
            PowerState::Discharging => {
                st.full_sent = false;
                // Reset hysteresis: nếu pin hồi lên trên (lowest_alerted + 5), cho phép báo lại khi tụt qua mốc đó.
                if let Some(prev) = st.lowest_alerted
                    && pct > prev.saturating_add(5)
                {
                    st.lowest_alerted = levels_desc
                        .iter()
                        .copied()
                        .filter(|&lvl| pct <= lvl.saturating_add(5))
                        .min();
                }

                // Tìm mốc thấp nhất đã tụt qua mà thấp hơn mốc đã báo trước đó.
                let next_hit = levels_desc
                    .iter()
                    .copied()
                    .filter(|&lvl| pct <= lvl && st.lowest_alerted.is_none_or(|prev| lvl < prev))
                    .min();
                if let Some(threshold) = next_hit {
                    st.lowest_alerted = Some(threshold);
                    events.push(AlertEvent::LowBattery {
                        device_id: id.to_string(),
                        device_name: name.to_string(),
                        percent: pct,
                        threshold,
                        critical: threshold <= 10,
                    });
                }
            }
            PowerState::Charging => {
                st.lowest_alerted = None;
                if emit_full && pct >= 100 && !st.full_sent {
                    st.full_sent = true;
                    events.push(AlertEvent::FullCharge {
                        device_id: id.to_string(),
                        device_name: name.to_string(),
                    });
                } else if pct < 95 {
                    st.full_sent = false;
                }
            }
            PowerState::Full => {
                st.lowest_alerted = None;
                if emit_full && !st.full_sent {
                    st.full_sent = true;
                    events.push(AlertEvent::FullCharge {
                        device_id: id.to_string(),
                        device_name: name.to_string(),
                    });
                }
            }
            PowerState::Sleep | PowerState::Disconnected => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AirPodsBattery, DeviceKind, PowerState};

    fn dev(id: &str, pct: u8, power: PowerState) -> BatteryDevice {
        BatteryDevice {
            id: id.into(),
            name: id.to_uppercase(),
            kind: DeviceKind::Mouse,
            percent: Some(pct),
            power,
            dpi: None,
            airpods: None,
            is_bluetooth: false,
        }
    }

    #[test]
    fn low_battery_fires_once_and_resets_with_hysteresis() {
        let mut eng = AlertEngine::new();
        assert!(eng.evaluate(&[dev("g703", 25, PowerState::Discharging)], 20).is_empty());
        assert_eq!(
            eng.evaluate(&[dev("g703", 20, PowerState::Discharging)], 20),
            vec![AlertEvent::LowBattery {
                device_id: "g703".into(),
                device_name: "G703".into(),
                percent: 20,
                threshold: 20,
                critical: false,
            }]
        );
        assert!(eng.evaluate(&[dev("g703", 19, PowerState::Discharging)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 24, PowerState::Discharging)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 26, PowerState::Discharging)], 20).is_empty());
        assert_eq!(
            eng.evaluate(&[dev("g703", 20, PowerState::Discharging)], 20).len(),
            1
        );
    }

    #[test]
    fn multi_level_20_10_5_fires_once_per_milestone_and_marks_critical() {
        let mut eng = AlertEngine::new();
        let levels = [20, 10, 5];

        assert!(eng.evaluate_levels(&[dev("g703", 25, PowerState::Discharging)], &levels).is_empty());

        let e20 = eng.evaluate_levels(&[dev("g703", 20, PowerState::Discharging)], &levels);
        assert_eq!(
            e20,
            vec![AlertEvent::LowBattery {
                device_id: "g703".into(),
                device_name: "G703".into(),
                percent: 20,
                threshold: 20,
                critical: false,
            }]
        );
        // Không lặp ở 15%
        assert!(eng.evaluate_levels(&[dev("g703", 15, PowerState::Discharging)], &levels).is_empty());

        // Chạm mốc 10% -> critical = true
        let e10 = eng.evaluate_levels(&[dev("g703", 10, PowerState::Discharging)], &levels);
        assert_eq!(
            e10,
            vec![AlertEvent::LowBattery {
                device_id: "g703".into(),
                device_name: "G703".into(),
                percent: 10,
                threshold: 10,
                critical: true,
            }]
        );

        // Chạm mốc 5% -> critical = true
        let e5 = eng.evaluate_levels(&[dev("g703", 5, PowerState::Discharging)], &levels);
        assert_eq!(
            e5,
            vec![AlertEvent::LowBattery {
                device_id: "g703".into(),
                device_name: "G703".into(),
                percent: 5,
                threshold: 5,
                critical: true,
            }]
        );
        // Không lặp tiếp ở 4%
        assert!(eng.evaluate_levels(&[dev("g703", 4, PowerState::Discharging)], &levels).is_empty());

        // Cắm sạc -> reset toàn bộ mốc
        assert!(eng.evaluate_levels(&[dev("g703", 12, PowerState::Charging)], &levels).is_empty());
        assert_eq!(
            eng.evaluate_levels(&[dev("g703", 9, PowerState::Discharging)], &levels),
            vec![AlertEvent::LowBattery {
                device_id: "g703".into(),
                device_name: "G703".into(),
                percent: 9,
                threshold: 10,
                critical: true,
            }]
        );
    }

    #[test]
    fn airpods_case_low_battery_alerts_independently_of_earbuds() {
        let mut eng = AlertEngine::new();
        let ap = BatteryDevice {
            id: "bt-airpods".into(),
            name: "AirPods 3".into(),
            kind: DeviceKind::Audio,
            percent: Some(100),
            power: PowerState::Charging,
            dpi: None,
            airpods: Some(AirPodsBattery {
                left: Some(100),
                right: Some(100),
                case: Some(10),
                charging_left: true,
                charging_right: true,
                charging_case: false,
            }),
            is_bluetooth: true,
        };
        let evs = eng.evaluate_levels(&[ap], &[20, 10, 5]);
        assert!(evs.contains(&AlertEvent::LowBattery {
            device_id: "bt-airpods-case".into(),
            device_name: "Hộp AirPods 3".into(),
            percent: 10,
            threshold: 10,
            critical: true,
        }));
    }

    #[test]
    fn low_battery_does_not_fire_when_charging_or_sleeping_or_waking() {
        let mut eng = AlertEngine::new();
        assert!(eng.evaluate(&[dev("g703", 15, PowerState::Charging)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 15, PowerState::Sleep)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 25, PowerState::Discharging)], 20).is_empty());
    }

    #[test]
    fn full_charge_fires_once_per_cycle_and_resets_on_unplug_or_below_95() {
        let mut eng = AlertEngine::new();
        assert!(eng.evaluate(&[dev("g703", 95, PowerState::Charging)], 20).is_empty());
        assert_eq!(
            eng.evaluate(&[dev("g703", 100, PowerState::Full)], 20),
            vec![AlertEvent::FullCharge {
                device_id: "g703".into(),
                device_name: "G703".into(),
            }]
        );
        assert!(eng.evaluate(&[dev("g703", 100, PowerState::Full)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 100, PowerState::Sleep)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 100, PowerState::Full)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 99, PowerState::Discharging)], 20).is_empty());
        assert_eq!(
            eng.evaluate(&[dev("g703", 100, PowerState::Charging)], 20).len(),
            1
        );
    }

    #[test]
    fn usb_unplug_to_dongle_preserves_device_id_state() {
        let mut eng = AlertEngine::new();
        assert!(eng.evaluate(&[dev("g703", 80, PowerState::Charging)], 20).is_empty());
        assert!(eng.evaluate(&[dev("g703", 80, PowerState::Discharging)], 20).is_empty());
    }
}
