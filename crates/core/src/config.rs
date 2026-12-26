#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub low_battery_pct: u8,
    pub low_battery_levels: Vec<u8>,
    pub poll_interval_secs: u64,
    pub hfp_guard: bool,
    pub preferred_mic: String,
    pub preferred_outputs: Vec<String>,
    pub hidden_audio: Vec<String>,
    pub g703_dpi_presets: Vec<u16>,
    pub g703_led: Option<String>,
    pub osd_capslock: bool,
    pub tray_device: Option<String>,
    pub airpods_min_rssi: i16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            low_battery_pct: 20,
            low_battery_levels: vec![20, 10, 5],
            poll_interval_secs: 60,
            hfp_guard: true,
            preferred_mic: "LCS USB Audio".to_string(),
            preferred_outputs: vec!["SMSL USB DAC".to_string()],
            hidden_audio: Vec::new(),
            g703_dpi_presets: vec![800, 1600, 3200],
            g703_led: None,
            osd_capslock: true,
            tray_device: None,
            airpods_min_rssi: -70,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiState {
    pub hfp_guard: Option<bool>,
    pub preferred_mic: Option<String>,
    /// `None` = dùng theo config.toml; `Some("")` = tự động (thấp nhất); `Some(id)` = ghim thiết bị đó lên khay.
    pub tray_device: Option<String>,
    /// Chế độ màu LED Logitech G703 ("off", "#RRGGBB", "breath:#RRGGBB", "cycle", "battery").
    pub g703_led: Option<String>,
}

pub fn default_config_template() -> &'static str {
    r##"# Cấu hình cuagear (%APPDATA%\cuagear\config.toml)
# File này chỉ đọc; các thao tác bật/tắt nhanh trên popup được lưu riêng ở state.toml.

# Các mốc cảnh báo pin yếu (%) — sắp xếp giảm dần, vd [20, 10, 5]
low_battery_levels = [20, 10, 5]

# Chu kỳ đọc pin nền cho thiết bị không dây (giây) — nằm trong khoảng 15..3600
poll_interval_secs = 60

# Tự động chặn Windows ép tai nghe Bluetooth sang Hands-Free bị rè
hfp_guard = true

# Micro ưu tiên (khớp chuỗi con, không phân biệt hoa thường)
preferred_mic = "LCS USB Audio"

# Danh sách thiết bị âm thanh đầu ra đưa lên đầu popup
preferred_outputs = ["SMSL USB DAC"]

# Danh sách thiết bị âm thanh muốn ẩn khỏi popup (vd: ["HP Z27n", "Sculptor"])
hidden_audio = []

# Các mức DPI nhanh cho Logitech G703
g703_dpi_presets = [800, 1600, 3200]

# Màu LED Logitech G703 ("off", "#2563EB", "cycle", "battery", hoặc "" = không can thiệp)
g703_led = ""

# Hiện thông báo nổi gọn (OSD) khi bật/tắt CapsLock
osd_capslock = true

# Ghim 1 thiết bị cố định lên icon khay ("g703", "monsgeek-m1w", hoặc "" = tự động thấp nhất)
tray_device = ""

# Ngưỡng RSSI tối thiểu để nhận pin BLE AirPods ở gần bàn (-95..-30 dBm)
airpods_min_rssi = -70
"##
}

pub fn parse_config(input: &str) -> Config {
    let mut cfg = Config::default();
    let mut saw_levels = false;
    let mut saw_single_low = false;
    for raw_line in input.lines() {
        let Some((key, val)) = parse_kv_line(raw_line) else {
            continue;
        };
        match key {
            "low_battery_pct" => {
                if let Ok(n) = val.parse::<u16>() {
                    cfg.low_battery_pct = n.clamp(5, 50) as u8;
                    saw_single_low = true;
                }
            }
            "low_battery_levels" => {
                if let Some(arr) = parse_u16_array(val) {
                    let mut valid: Vec<u8> = arr
                        .into_iter()
                        .filter(|&v| v > 0)
                        .map(|v| v.clamp(1, 95) as u8)
                        .collect();
                    valid.sort_unstable_by(|a, b| b.cmp(a));
                    valid.dedup();
                    if !valid.is_empty() {
                        cfg.low_battery_pct = valid[0].clamp(5, 50);
                        cfg.low_battery_levels = valid;
                        saw_levels = true;
                    }
                }
            }
            "poll_interval_secs" => {
                if let Ok(n) = val.parse::<u64>() {
                    cfg.poll_interval_secs = n.clamp(15, 3600);
                }
            }
            "hfp_guard" => {
                if let Some(b) = parse_bool(val) {
                    cfg.hfp_guard = b;
                }
            }
            "preferred_mic" => {
                if let Some(s) = parse_string(val) {
                    cfg.preferred_mic = s;
                }
            }
            "preferred_outputs" => {
                if let Some(arr) = parse_string_array(val) {
                    cfg.preferred_outputs = arr;
                }
            }
            "hidden_audio" => {
                if let Some(arr) = parse_string_array(val) {
                    cfg.hidden_audio = arr;
                }
            }
            "g703_dpi_presets" => {
                if let Some(arr) = parse_u16_array(val) {
                    let valid: Vec<u16> = arr
                        .into_iter()
                        .map(|d| d.clamp(100, 25600))
                        .collect();
                    if !valid.is_empty() {
                        cfg.g703_dpi_presets = valid;
                    }
                }
            }
            "g703_led" => {
                if let Some(s) = parse_string(val) {
                    let trimmed = s.trim();
                    cfg.g703_led = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
            }
            "osd_capslock" => {
                if let Some(b) = parse_bool(val) {
                    cfg.osd_capslock = b;
                }
            }
            "tray_device" => {
                if let Some(s) = parse_string(val) {
                    let trimmed = s.trim();
                    cfg.tray_device = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
            }
            "airpods_min_rssi" => {
                if let Ok(n) = val.parse::<i16>() {
                    cfg.airpods_min_rssi = n.clamp(-95, -30);
                }
            }
            _ => {}
        }
    }
    if saw_single_low && !saw_levels {
        cfg.low_battery_levels = vec![cfg.low_battery_pct];
    }
    cfg
}

pub fn parse_ui_state(input: &str) -> UiState {
    let mut st = UiState::default();
    for raw_line in input.lines() {
        let Some((key, val)) = parse_kv_line(raw_line) else {
            continue;
        };
        match key {
            "hfp_guard" => {
                if let Some(b) = parse_bool(val) {
                    st.hfp_guard = Some(b);
                }
            }
            "preferred_mic" => {
                if let Some(s) = parse_string(val) {
                    st.preferred_mic = Some(s);
                }
            }
            "tray_device" => {
                if let Some(s) = parse_string(val) {
                    st.tray_device = Some(s);
                }
            }
            "g703_led" => {
                if let Some(s) = parse_string(val) {
                    st.g703_led = Some(s);
                }
            }
            _ => {}
        }
    }
    st
}

pub fn serialize_ui_state(state: &UiState) -> String {
    let mut out = String::from("# Auto-generated by cuagear\n");
    if let Some(b) = state.hfp_guard {
        out.push_str(&format!("hfp_guard = {b}\n"));
    }
    if let Some(ref mic) = state.preferred_mic {
        out.push_str(&format!("preferred_mic = \"{}\"\n", escape_string(mic)));
    }
    if let Some(ref dev) = state.tray_device {
        out.push_str(&format!("tray_device = \"{}\"\n", escape_string(dev)));
    }
    if let Some(ref led) = state.g703_led {
        out.push_str(&format!("g703_led = \"{}\"\n", escape_string(led)));
    }
    out
}

pub fn merge(config: &Config, state: &UiState) -> Config {
    let mut out = config.clone();
    if let Some(b) = state.hfp_guard {
        out.hfp_guard = b;
    }
    if let Some(ref mic) = state.preferred_mic {
        out.preferred_mic = mic.clone();
    }
    if let Some(ref dev) = state.tray_device {
        let trimmed = dev.trim();
        out.tray_device = (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if let Some(ref led) = state.g703_led {
        let trimmed = led.trim();
        out.g703_led = (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    out
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_kv_line(line: &str) -> Option<(&str, &str)> {
    let clean = strip_comment(line).trim();
    if clean.is_empty() || clean.starts_with('[') {
        return None;
    }
    let (k, v) = clean.split_once('=')?;
    let key = k.trim();
    let val = v.trim();
    (!key.is_empty() && !val.is_empty()).then_some((key, val))
}

fn parse_bool(val: &str) -> Option<bool> {
    match val {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_string(val: &str) -> Option<String> {
    let inner = val.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

fn escape_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn split_array_items(val: &str) -> Option<Vec<&str>> {
    let inner = val.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                let part = inner[start..idx].trim();
                if !part.is_empty() {
                    items.push(part);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        items.push(tail);
    }
    Some(items)
}

fn parse_string_array(val: &str) -> Option<Vec<String>> {
    let items = split_array_items(val)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(parse_string(item)?);
    }
    Some(out)
}

fn parse_u16_array(val: &str) -> Option<Vec<u16>> {
    let items = split_array_items(val)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(item.parse::<u16>().ok()?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_spec_values() {
        let cfg = Config::default();
        assert_eq!(cfg.low_battery_pct, 20);
        assert_eq!(cfg.poll_interval_secs, 60);
        assert!(cfg.hfp_guard);
        assert_eq!(cfg.preferred_mic, "LCS USB Audio");
        assert_eq!(cfg.preferred_outputs, vec!["SMSL USB DAC"]);
        assert_eq!(cfg.g703_dpi_presets, vec![800, 1600, 3200]);
        assert!(cfg.osd_capslock);
    }

    #[test]
    fn parses_valid_toml_with_comments_arrays_and_strings() {
        let parsed = parse_config(default_config_template());
        assert_eq!(parsed, Config::default());

        let custom = r#"
# user config
low_battery_pct = 15 # warn earlier
poll_interval_secs = 90
hfp_guard = false
preferred_mic = "Microphone (LCS USB Audio)"
preferred_outputs = ["Speakers (2- SMSL USB DAC)", "AirPods #1"]
hidden_audio = ["HP Z27n", "Sculptor"]
g703_dpi_presets = [400, 800, 1600, 2400]
osd_capslock = false
"#;
        let cfg = parse_config(custom);
        assert_eq!(cfg.low_battery_pct, 15);
        assert_eq!(cfg.poll_interval_secs, 90);
        assert!(!cfg.hfp_guard);
        assert_eq!(cfg.preferred_mic, "Microphone (LCS USB Audio)");
        assert_eq!(
            cfg.preferred_outputs,
            vec!["Speakers (2- SMSL USB DAC)", "AirPods #1"]
        );
        assert_eq!(cfg.hidden_audio, vec!["HP Z27n", "Sculptor"]);
        assert_eq!(cfg.g703_dpi_presets, vec![400, 800, 1600, 2400]);
        assert!(!cfg.osd_capslock);
    }

    #[test]
    fn malformed_and_out_of_range_values_clamp_safely() {
        let bad = r#"
not a valid line
unknown_key = "ignored"
low_battery_pct = 0
poll_interval_secs = 2
g703_dpi_presets = []
osd_capslock = maybe
"#;
        let cfg = parse_config(bad);
        assert_eq!(cfg.low_battery_pct, 5);
        assert_eq!(cfg.poll_interval_secs, 15);
        assert_eq!(cfg.g703_dpi_presets, vec![800, 1600, 3200]);
        assert!(cfg.osd_capslock);

        let high = parse_config("low_battery_pct = 150\npoll_interval_secs = 99999\n");
        assert_eq!(high.low_battery_pct, 50);
        assert_eq!(high.poll_interval_secs, 3600);
    }

    #[test]
    fn ui_state_roundtrip_and_merge_precedence() {
        let st = UiState {
            hfp_guard: Some(false),
            preferred_mic: Some("Mic \"Pro\" \\1".into()),
            tray_device: None,
            g703_led: Some("#2563EB".into()),
        };
        let raw = serialize_ui_state(&st);
        let parsed = parse_ui_state(&raw);
        assert_eq!(parsed, st);

        let merged = merge(&Config::default(), &parsed);
        assert!(!merged.hfp_guard);
        assert_eq!(merged.preferred_mic, "Mic \"Pro\" \\1");
        assert_eq!(merged.g703_led.as_deref(), Some("#2563EB"));

        let partial = UiState {
            hfp_guard: None,
            preferred_mic: Some("Desk Mic".into()),
            tray_device: None,
            g703_led: None,
        };
        let merged2 = merge(&Config::default(), &partial);
        assert!(merged2.hfp_guard);
        assert_eq!(merged2.preferred_mic, "Desk Mic");
    }

    #[test]
    fn tray_device_persists_in_ui_state_and_merges_with_config() {
        let st = UiState {
            hfp_guard: Some(true),
            preferred_mic: None,
            tray_device: Some("g703".into()),
            g703_led: None,
        };
        let raw = serialize_ui_state(&st);
        let parsed = parse_ui_state(&raw);
        assert_eq!(parsed.tray_device.as_deref(), Some("g703"));

        let merged = merge(&Config::default(), &parsed);
        assert_eq!(merged.tray_device.as_deref(), Some("g703"));

        let from_cfg = parse_config("tray_device = \"monsgeek-m1w\"\nlow_battery_levels = [5, 20, 10, 10]\n");
        assert_eq!(from_cfg.tray_device.as_deref(), Some("monsgeek-m1w"));
        assert_eq!(from_cfg.low_battery_levels, vec![20, 10, 5]);
        assert_eq!(from_cfg.low_battery_pct, 20);
    }
}
