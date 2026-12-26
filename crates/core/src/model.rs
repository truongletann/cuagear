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
