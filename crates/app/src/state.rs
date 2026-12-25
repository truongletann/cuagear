use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime};

use cuagear_core::alerts::{AlertEngine, AlertEvent};
use cuagear_core::config::{self, Config, UiState};
use cuagear_core::model::{AudioEndpoint, BatteryDevice, BluetoothDevice, DeviceKind, PowerState};
use cuagear_core::tray_summary::{self, TraySummary};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::win::{ComGuard, audio, bluetooth, hid};

pub const WM_APP_REFRESH: u32 = WM_APP + 1;
pub const WM_APP_ALERT: u32 = WM_APP + 2;
pub const WM_APP_SHOW_POPUP: u32 = WM_APP + 3;

#[derive(Debug, Clone)]
pub struct AppSnapshot {
    pub devices: Vec<BatteryDevice>,
    pub tray: TraySummary,
    pub bt_enabled: bool,
    pub bt_devices: Vec<BluetoothDevice>,
    pub audio_endpoints: Vec<AudioEndpoint>,
    pub config: Config,
    pub ui_state: UiState,
}

impl Default for AppSnapshot {
    fn default() -> Self {
        let cfg = Config::default();
        let tray = tray_summary::summarize(&[], cfg.low_battery_pct);
        Self {
            devices: Vec::new(),
            tray,
            bt_enabled: false,
            bt_devices: Vec::new(),
            audio_endpoints: Vec::new(),
            config: cfg,
            ui_state: UiState::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum WorkerCmd {
    RefreshNow,
    RefreshAudioOnly,
    SetG703Dpi(u16),
    SetBtRadio(bool),
    ToggleBtDevice {
        address: u64,
        name: String,
        connect: bool,
    },
    SetAudioOutput(String),
    SetAudioInput(String),
    ToggleHfpGuard,
    Shutdown,
}

pub fn apply_manual_mic_choice(ui_state: &mut UiState, selected: &AudioEndpoint) {
    if selected.is_hands_free {
        ui_state.hfp_guard = Some(false);
    } else {
        ui_state.preferred_mic = Some(selected.name.clone());
    }
}

pub fn merge_config_with_state(cfg: &Config, state: &UiState) -> Config {
    config::merge(cfg, state)
}

pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("cuagear"))
}

pub fn config_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("config.toml"))
}

pub fn state_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("state.toml"))
}

fn load_config_and_mtime() -> (Config, Option<SystemTime>) {
    let Some(path) = config_path() else {
        return (Config::default(), None);
    };
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let cfg = std::fs::read_to_string(&path)
        .map(|s| config::parse_config(&s))
        .unwrap_or_default();
    (cfg, mtime)
}

fn load_ui_state() -> UiState {
    let Some(path) = state_path() else {
        return UiState::default();
    };
    std::fs::read_to_string(&path)
        .map(|s| config::parse_ui_state(&s))
        .unwrap_or_default()
}

fn save_ui_state(st: &UiState) {
    let Some(dir) = config_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("state.toml"), config::serialize_ui_state(st));
}

pub struct AppController {
    snapshot: Mutex<AppSnapshot>,
    alerts: Mutex<Vec<AlertEvent>>,
    tx: mpsc::Sender<WorkerCmd>,
}

impl AppController {
    pub fn start(hwnd: HWND, debug: bool) -> Arc<Self> {
        let (base_cfg, mut cfg_mtime) = load_config_and_mtime();
        let ui_state = load_ui_state();
        let eff_cfg = merge_config_with_state(&base_cfg, &ui_state);
        let initial = AppSnapshot {
            tray: tray_summary::summarize(&[], eff_cfg.low_battery_pct),
            config: eff_cfg,
            ui_state: ui_state.clone(),
            ..Default::default()
        };

        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        let controller = Arc::new(Self {
            snapshot: Mutex::new(initial),
            alerts: Mutex::new(Vec::new()),
            tx: tx.clone(),
        });

        let hwnd_raw = hwnd.0 as isize;
        let ctrl_bg = Arc::clone(&controller);
        let tx_audio = tx.clone();

        std::thread::spawn(move || {
            let _com = ComGuard::mta();
            let _watcher = audio::start_audio_watcher(Arc::new(move || {
                let _ = tx_audio.send(WorkerCmd::RefreshAudioOnly);
            }))
            .ok();

            let mut base_cfg = base_cfg;
            let mut ui_state = ui_state;
            let mut alert_engine = AlertEngine::new();
            let mut cached_pct: HashMap<String, u8> = HashMap::new();

            // Lần quét đầu tiên ngay khi khởi động
            run_full_refresh(
                &ctrl_bg,
                hwnd_raw,
                &mut base_cfg,
                &mut cfg_mtime,
                &ui_state,
                &mut alert_engine,
                &mut cached_pct,
                debug,
            );

            loop {
                let wait = Duration::from_secs(
                    merge_config_with_state(&base_cfg, &ui_state).poll_interval_secs,
                );
                match rx.recv_timeout(wait) {
                    Ok(WorkerCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) | Ok(WorkerCmd::RefreshNow) => {
                        run_full_refresh(
                            &ctrl_bg,
                            hwnd_raw,
                            &mut base_cfg,
                            &mut cfg_mtime,
                            &ui_state,
                            &mut alert_engine,
                            &mut cached_pct,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::RefreshAudioOnly) => {
                        refresh_audio_and_hfp(&ctrl_bg, hwnd_raw, &base_cfg, &ui_state, debug);
                    }
                    Ok(WorkerCmd::SetG703Dpi(dpi)) => {
                        if let Err(e) = hid::set_g703_dpi(dpi)
                            && debug
                        {
                            eprintln!("[worker] SetG703Dpi({dpi}) lỗi: {e}");
                        }
                        run_full_refresh(
                            &ctrl_bg,
                            hwnd_raw,
                            &mut base_cfg,
                            &mut cfg_mtime,
                            &ui_state,
                            &mut alert_engine,
                            &mut cached_pct,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::SetBtRadio(on)) => {
                        if let Err(e) = bluetooth::set_radio_enabled(on)
                            && debug
                        {
                            eprintln!("[worker] SetBtRadio({on}) lỗi: {e}");
                        }
                        std::thread::sleep(Duration::from_millis(300));
                        run_full_refresh(
                            &ctrl_bg,
                            hwnd_raw,
                            &mut base_cfg,
                            &mut cfg_mtime,
                            &ui_state,
                            &mut alert_engine,
                            &mut cached_pct,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::ToggleBtDevice {
                        address,
                        name,
                        connect,
                    }) => {
                        let res = if connect {
                            bluetooth::connect_and_switch_audio(address, &name, 8_000)
                        } else {
                            bluetooth::set_device_connected(address, false)
                        };
                        if let Err(e) = res
                            && debug
                        {
                            eprintln!("[worker] ToggleBtDevice({name}, {connect}) lỗi: {e}");
                        }
                        run_full_refresh(
                            &ctrl_bg,
                            hwnd_raw,
                            &mut base_cfg,
                            &mut cfg_mtime,
                            &ui_state,
                            &mut alert_engine,
                            &mut cached_pct,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::SetAudioOutput(id)) => {
                        if let Err(e) = audio::set_default_output(&id)
                            && debug
                        {
                            eprintln!("[worker] SetAudioOutput lỗi: {e}");
                        }
                        refresh_audio_and_hfp(&ctrl_bg, hwnd_raw, &base_cfg, &ui_state, debug);
                    }
                    Ok(WorkerCmd::SetAudioInput(id)) => {
                        let selected = ctrl_bg
                            .snapshot()
                            .audio_endpoints
                            .into_iter()
                            .find(|e| e.id == id);
                        if let Some(ep) = selected {
                            apply_manual_mic_choice(&mut ui_state, &ep);
                            save_ui_state(&ui_state);
                        }
                        if let Err(e) = audio::set_default_input(&id)
                            && debug
                        {
                            eprintln!("[worker] SetAudioInput lỗi: {e}");
                        }
                        refresh_audio_and_hfp(&ctrl_bg, hwnd_raw, &base_cfg, &ui_state, debug);
                    }
                    Ok(WorkerCmd::ToggleHfpGuard) => {
                        let current = merge_config_with_state(&base_cfg, &ui_state).hfp_guard;
                        ui_state.hfp_guard = Some(!current);
                        save_ui_state(&ui_state);
                        refresh_audio_and_hfp(&ctrl_bg, hwnd_raw, &base_cfg, &ui_state, debug);
                    }
                }
            }
        });

        controller
    }

    pub fn snapshot(&self) -> AppSnapshot {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn send(&self, cmd: WorkerCmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn take_alerts(&self) -> Vec<AlertEvent> {
        self.alerts
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

fn post_ui(hwnd_raw: isize, msg: u32) {
    if hwnd_raw == 0 {
        return;
    }
    // SAFETY: PostMessageW gửi thông báo không đồng bộ tới cửa sổ UI hợp lệ.
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

fn maybe_reload_config(base_cfg: &mut Config, cfg_mtime: &mut Option<SystemTime>) {
    let Some(path) = config_path() else { return };
    let new_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if new_mtime != *cfg_mtime {
        *cfg_mtime = new_mtime;
        *base_cfg = std::fs::read_to_string(&path)
            .map(|s| config::parse_config(&s))
            .unwrap_or_default();
    }
}

fn enforce_hfp(eff: &Config, endpoints: &[AudioEndpoint], debug: bool) -> bool {
    match audio::decide_hfp_action(
        eff.hfp_guard,
        audio::is_internal_switch(),
        &eff.preferred_mic,
        endpoints,
    ) {
        audio::HfpAction::None => false,
        audio::HfpAction::RestoreCapture(id) => {
            if debug {
                eprintln!("[hfp-guard] khôi phục Mic về {id}");
            }
            let _ = audio::set_default_input(&id);
            true
        }
        audio::HfpAction::RestoreCommRender(id) => {
            if debug {
                eprintln!("[hfp-guard] khôi phục Render eCommunications về {id}");
            }
            let _ = audio::set_default_comm_endpoint(&id);
            true
        }
    }
}

fn refresh_audio_and_hfp(
    ctrl: &AppController,
    hwnd_raw: isize,
    base_cfg: &Config,
    ui_state: &UiState,
    debug: bool,
) {
    let eff = merge_config_with_state(base_cfg, ui_state);
    let mut eps = audio::list_endpoints().unwrap_or_default();
    if enforce_hfp(&eff, &eps, debug) {
        eps = audio::list_endpoints().unwrap_or(eps);
    }
    if let Ok(mut snap) = ctrl.snapshot.lock() {
        snap.audio_endpoints = eps;
        snap.config = eff;
        snap.ui_state = ui_state.clone();
    }
    post_ui(hwnd_raw, WM_APP_REFRESH);
}

#[allow(clippy::too_many_arguments)]
fn run_full_refresh(
    ctrl: &AppController,
    hwnd_raw: isize,
    base_cfg: &mut Config,
    cfg_mtime: &mut Option<SystemTime>,
    ui_state: &UiState,
    alert_engine: &mut AlertEngine,
    cached_pct: &mut HashMap<String, u8>,
    debug: bool,
) {
    maybe_reload_config(base_cfg, cfg_mtime);
    let eff = merge_config_with_state(base_cfg, ui_state);

    let mut devices = Vec::new();
    if let Some(g703) = hid::poll_g703(
        &eff.g703_dpi_presets,
        cached_pct.get("g703").copied(),
        debug,
    ) {
        if let Some(p) = g703.percent {
            cached_pct.insert(g703.id.clone(), p);
        }
        devices.push(g703);
    }

    if let Some(m1w) = hid::poll_monsgeek_m1w(cached_pct.get("monsgeek-m1w").copied(), debug) {
        if let Some(p) = m1w.percent {
            cached_pct.insert(m1w.id.clone(), p);
        }
        devices.push(m1w);
    }

    let bt_enabled = bluetooth::radio_enabled().unwrap_or(false);
    let bt_devices = bluetooth::list_paired_devices();
    for bt in &bt_devices {
        if bt.connected {
            if let Some(p) = bt.battery_pct {
                cached_pct.insert(bt.id.clone(), p);
            }
            devices.push(BatteryDevice {
                id: bt.id.clone(),
                name: bt.name.clone(),
                kind: DeviceKind::Audio,
                percent: bt.battery_pct,
                power: PowerState::Discharging,
                dpi: None,
                is_bluetooth: true,
            });
        }
    }

    let mut eps = audio::list_endpoints().unwrap_or_default();
    if enforce_hfp(&eff, &eps, debug) {
        eps = audio::list_endpoints().unwrap_or(eps);
    }

    let tray = tray_summary::summarize(&devices, eff.low_battery_pct);
    let new_alerts = alert_engine.evaluate(&devices, eff.low_battery_pct);

    if debug {
        eprintln!(
            "[refresh] devices={} bt={} audio={} tray={:?}",
            devices.len(),
            bt_enabled,
            eps.len(),
            tray.percent
        );
    }

    if let Ok(mut snap) = ctrl.snapshot.lock() {
        snap.devices = devices;
        snap.tray = tray;
        snap.bt_enabled = bt_enabled;
        snap.bt_devices = bt_devices;
        snap.audio_endpoints = eps;
        snap.config = eff;
        snap.ui_state = ui_state.clone();
    }

    post_ui(hwnd_raw, WM_APP_REFRESH);
    if !new_alerts.is_empty() {
        if let Ok(mut q) = ctrl.alerts.lock() {
            q.extend(new_alerts);
        }
        post_ui(hwnd_raw, WM_APP_ALERT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_mtime_reload_preserves_ui_state_overrides() {
        let base = config::parse_config("low_battery_pct = 15\nhfp_guard = true\n");
        let st = UiState {
            hfp_guard: Some(false),
            preferred_mic: None,
        };
        let eff = merge_config_with_state(&base, &st);
        assert_eq!(eff.low_battery_pct, 15);
        assert!(!eff.hfp_guard);
    }

    #[test]
    fn manual_hands_free_mic_selection_pauses_hfp_guard() {
        let mut st = UiState {
            hfp_guard: Some(true),
            preferred_mic: Some("LCS USB Audio".into()),
        };
        let hfp_ep = AudioEndpoint {
            id: "hfp".into(),
            name: "Headset (AirPods Hands-Free)".into(),
            is_input: true,
            is_default: false,
            is_default_comm: false,
            is_hands_free: true,
            is_bluetooth: true,
        };
        apply_manual_mic_choice(&mut st, &hfp_ep);
        assert_eq!(st.hfp_guard, Some(false));

        let usb_ep = AudioEndpoint {
            id: "usb".into(),
            name: "Microphone (Desk USB)".into(),
            is_input: true,
            is_default: false,
            is_default_comm: false,
            is_hands_free: false,
            is_bluetooth: false,
        };
        apply_manual_mic_choice(&mut st, &usb_ep);
        assert_eq!(st.preferred_mic.as_deref(), Some("Microphone (Desk USB)"));
    }
}
