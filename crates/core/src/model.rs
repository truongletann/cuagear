#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    Audio,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerState {
    Discharging,
    Charging,
    Full,
    Sleep,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum G703LedMode {
    Off,
    Fixed(u8, u8, u8),
    Breathing(u8, u8, u8),
    Cycle,
    Battery,
}

impl G703LedMode {
    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("off") {
            return Some(Self::Off);
        }
        if t.eq_ignore_ascii_case("cycle") {
            return Some(Self::Cycle);
        }
        if t.eq_ignore_ascii_case("battery") {
            return Some(Self::Battery);
        }
        if let Some(hex) = t.strip_prefix("breath:") {
            let (r, g, b) = parse_hex_rgb(hex)?;
            return Some(Self::Breathing(r, g, b));
        }
        let (r, g, b) = parse_hex_rgb(t)?;
        Some(Self::Fixed(r, g, b))
    }

    pub fn to_config_string(self) -> String {
        match self {
            Self::Off => "off".to_string(),
            Self::Fixed(r, g, b) => format!("#{r:02X}{g:02X}{b:02X}"),
            Self::Breathing(r, g, b) => format!("breath:#{r:02X}{g:02X}{b:02X}"),
            Self::Cycle => "cycle".to_string(),
            Self::Battery => "battery".to_string(),
        }
    }

    pub fn resolve_for_battery(self, percent: Option<u8>) -> Self {
        match self {
            Self::Battery => match percent {
                Some(p) if p <= 20 => Self::Fixed(239, 68, 68),   // đỏ #EF4444
                Some(p) if p <= 50 => Self::Fixed(245, 158, 11),  // vàng cam #F59E0B
                _ => Self::Fixed(34, 197, 94),                    // xanh lá #22C55E
            },
            other => other,
        }
    }
}

fn parse_hex_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpiState {
    pub current: u16,
    pub presets: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirPodsBattery {
    pub left: Option<u8>,
    pub right: Option<u8>,
    pub case: Option<u8>,
    pub charging_left: bool,
    pub charging_right: bool,
    pub charging_case: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub percent: Option<u8>,
    pub power: PowerState,
    pub dpi: Option<DpiState>,
    pub airpods: Option<AirPodsBattery>,
    pub is_bluetooth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub is_input: bool,
    pub is_default: bool,
    pub is_default_comm: bool,
    pub is_hands_free: bool,
    pub is_bluetooth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub id: String,
    pub name: String,
    pub address: u64,
    pub connected: bool,
    pub battery_pct: Option<u8>,
}
