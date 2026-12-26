use std::collections::BTreeMap;

use crate::model::{BatteryDevice, PowerState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertEvent {
    LowBattery {
        device_id: String,
        device_name: String,
        percent: u8,
    },
    FullCharge {
        device_id: String,
        device_name: String,
    },
}

#[derive(Debug, Default, Clone, Copy)]
struct DeviceAlertState {
    low_sent: bool,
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
        let mut events = Vec::new();
        for d in devices {
            if matches!(d.power, PowerState::Sleep | PowerState::Disconnected) {
                continue;
            }
            let Some(pct) = d.percent else { continue };
            let st = self.states.entry(d.id.clone()).or_default();

            match d.power {
                PowerState::Discharging => {
                    st.full_sent = false;
                    if pct <= low_threshold && !st.low_sent {
                        st.low_sent = true;
                        events.push(AlertEvent::LowBattery {
                            device_id: d.id.clone(),
                            device_name: d.name.clone(),
                            percent: pct,
                        });
                    } else if pct > low_threshold.saturating_add(5) {
                        st.low_sent = false;
                    }
                }
                PowerState::Charging => {
                    st.low_sent = false;
                    if pct >= 100 && !st.full_sent {
                        st.full_sent = true;
                        events.push(AlertEvent::FullCharge {
                            device_id: d.id.clone(),
                            device_name: d.name.clone(),
                        });
                    } else if pct < 95 {
                        st.full_sent = false;
                    }
                }
                PowerState::Full => {
                    st.low_sent = false;
                    if !st.full_sent {
                        st.full_sent = true;
                        events.push(AlertEvent::FullCharge {
                            device_id: d.id.clone(),
                            device_name: d.name.clone(),
                        });
                    }
                }
                PowerState::Sleep | PowerState::Disconnected => {}
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeviceKind, PowerState};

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
