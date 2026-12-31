use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use cuagear_core::alerts::{AlertEngine, AlertEvent};
use cuagear_core::config::{self, Config, UiState};
use cuagear_core::model::{
    AudioEndpoint, BatteryDevice, BluetoothDevice, DeviceKind, G703LedMode, PowerState,
};
use cuagear_core::protocol::apple_ble::{self, AirPodsReading};
use cuagear_core::tray_summary::{self, TraySummary};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::win::{ComGuard, audio, bluetooth, hid};

pub const WM_APP_REFRESH: u32 = WM_APP + 1;
pub const WM_APP_ALERT: u32 = WM_APP + 2;
pub const WM_APP_SHOW_POPUP: u32 = WM_APP + 3;
pub const WM_APP_UPDATE_DONE: u32 = WM_APP + 4;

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
    AirPodsBleReading(AirPodsReading),
    SetG703Dpi(u16),
    SetG703Led(G703LedMode),
    SetBtRadio(bool),
    ToggleBtDevice {
        address: u64,
        name: String,
        connect: bool,
    },
    SetAudioOutput(String),
    SetAudioInput(String),
    ToggleHfpGuard,
    ToggleTrayPin(String),
    SetTrayDevice(Option<String>),
    Shutdown,
}

/// Chọn Mic Hands-Free thủ công chỉ tạm dừng HFP Guard trong phiên hiện tại (không ghi false vào state.toml).
/// Chọn lại Mic thường sẽ tự bật lại HFP Guard và lưu `preferred_mic`.
pub fn apply_manual_mic_choice(
    ui_state: &mut UiState,
    hfp_paused_for_session: &mut bool,
    selected: &AudioEndpoint,
) {
    if selected.is_hands_free {
        *hfp_paused_for_session = true;
    } else {
        *hfp_paused_for_session = false;
        ui_state.preferred_mic = Some(selected.name.clone());
    }
}

pub fn merge_config_with_state(cfg: &Config, state: &UiState) -> Config {
    config::merge(cfg, state)
}

fn effective_config(base_cfg: &Config, ui_state: &UiState, hfp_paused_for_session: bool) -> Config {
    let mut eff = merge_config_with_state(base_cfg, ui_state);
    if hfp_paused_for_session {
        eff.hfp_guard = false;
    }
    eff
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

#[derive(Debug, Default)]
struct G703UnplugSettler {
    prev_power: Option<PowerState>,
    settle_until: Option<Instant>,
}

impl G703UnplugSettler {
    /// Chặn nhảy vọt % ảo (vd 62% -> 93%) trong vài giây đầu ngay sau khi rút dây sạc G703
    /// do điện áp bề mặt pin Li-Po chưa kịp hạ về điện áp nghỉ, và trả về `true` nếu cần đo lại sau 3s.
    fn apply(&mut self, dev: &mut BatteryDevice, cached_pct: Option<u8>, now: Instant) -> bool {
        let mut need_recheck = false;
        let was_plugged = matches!(
            self.prev_power,
            Some(PowerState::Charging | PowerState::Full)
        );
        match dev.power {
            PowerState::Charging | PowerState::Full => {
                self.settle_until = None;
            }
            PowerState::Discharging => {
                if was_plugged {
                    self.settle_until = Some(now + Duration::from_secs(4));
                    need_recheck = true;
                }
                if let Some(until) = self.settle_until {
                    if now < until {
                        if let (Some(prev), Some(cur)) = (cached_pct, dev.percent)
                            && cur > prev.saturating_add(8)
                        {
                            dev.percent = Some(prev);
                            need_recheck = true;
                        }
                    } else {
                        self.settle_until = None;
                    }
                }
            }
            PowerState::Sleep | PowerState::Disconnected => {}
        }
        if !matches!(dev.power, PowerState::Sleep | PowerState::Disconnected) {
            self.prev_power = Some(dev.power);
        }
        need_recheck
    }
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
        let tx_ble = tx.clone();
        let tx_bt = tx.clone();

        std::thread::spawn(move || {
            let _com = ComGuard::mta();
            let _watcher = audio::start_audio_watcher(Arc::new(move || {
                let _ = tx_audio.send(WorkerCmd::RefreshAudioOnly);
            }))
            .ok();

            let mut base_cfg = base_cfg;
            let mut ui_state = ui_state;
            let mut hfp_paused_for_session = false;
            let mut hfp_fail_streak = 0u32;
            let mut alert_engine = AlertEngine::new();
            let mut cached_pct: HashMap<String, u8> = HashMap::new();
            let mut last_airpods: Option<(AirPodsReading, Instant)> = None;
            let mut last_applied_g703_led: Option<G703LedMode> = None;
            let mut g703_was_sleeping = true;
            let mut g703_settler = G703UnplugSettler::default();

            let _ble_watcher = bluetooth::start_airpods_ble_watcher(
                Arc::new(move |reading| {
                    let _ = tx_ble.send(WorkerCmd::AirPodsBleReading(reading));
                }),
                base_cfg.airpods_min_rssi,
                debug,
            )
            .ok();

            let quick = run_full_refresh(
                &ctrl_bg,
                hwnd_raw,
                &mut base_cfg,
                &mut cfg_mtime,
                &ui_state,
                hfp_paused_for_session,
                &mut hfp_fail_streak,
                &mut alert_engine,
                &mut cached_pct,
                &last_airpods,
                &mut last_applied_g703_led,
                &mut g703_was_sleeping,
                &mut g703_settler,
                debug,
            );
            let mut next_full_poll = Instant::now()
                + if quick {
                    Duration::from_secs(3)
                } else {
                    Duration::from_secs(
                        effective_config(&base_cfg, &ui_state, hfp_paused_for_session)
                            .poll_interval_secs,
                    )
                };

            loop {
                let wait = next_full_poll.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(WorkerCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) | Ok(WorkerCmd::RefreshNow) => {
                        let quick = run_full_refresh(
                            &ctrl_bg,
                            hwnd_raw,
                            &mut base_cfg,
                            &mut cfg_mtime,
                            &ui_state,
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            &mut alert_engine,
                            &mut cached_pct,
                            &last_airpods,
                            &mut last_applied_g703_led,
                            &mut g703_was_sleeping,
                            &mut g703_settler,
                            debug,
                        );
                        next_full_poll = Instant::now()
                            + if quick {
                                Duration::from_secs(3)
                            } else {
                                Duration::from_secs(
                                    effective_config(&base_cfg, &ui_state, hfp_paused_for_session)
                                        .poll_interval_secs,
                                )
                            };
                    }
                    Ok(WorkerCmd::AirPodsBleReading(reading)) => {
                        let changed = last_airpods
                            .as_ref()
                            .is_none_or(|(prev, _)| prev.battery != reading.battery);
                        last_airpods = Some((reading, Instant::now()));
                        if changed {
                            apply_airpods_update(
                                &ctrl_bg,
                                hwnd_raw,
                                &base_cfg,
                                &ui_state,
                                hfp_paused_for_session,
                                &mut alert_engine,
                                &last_airpods,
                            );
                        }
                    }
                    Ok(WorkerCmd::RefreshAudioOnly) => {
                        refresh_audio_and_hfp(
                            &ctrl_bg,
                            hwnd_raw,
                            &base_cfg,
                            &ui_state,
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            debug,
                        );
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
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            &mut alert_engine,
                            &mut cached_pct,
                            &last_airpods,
                            &mut last_applied_g703_led,
                            &mut g703_was_sleeping,
                            &mut g703_settler,
                            debug,
                        );
                        next_full_poll = Instant::now()
                            + Duration::from_secs(
                                effective_config(&base_cfg, &ui_state, hfp_paused_for_session)
                                    .poll_interval_secs,
                            );
                    }
                    Ok(WorkerCmd::SetG703Led(mode)) => {
                        ui_state.g703_led = Some(mode.to_config_string());
                        save_ui_state(&ui_state);
                        let cur_pct = cached_pct.get("g703").copied();
                        let resolved = mode.resolve_for_battery(cur_pct);
                        match hid::set_g703_led(mode, cur_pct, debug) {
                            Ok(()) => {
                                last_applied_g703_led = Some(resolved);
                                g703_was_sleeping = false;
                            }
                            Err(e) => {
                                last_applied_g703_led = None;
                                if debug {
                                    eprintln!("[worker] SetG703Led({mode:?}) lỗi: {e}");
                                }
                            }
                        }
                        let eff = effective_config(&base_cfg, &ui_state, hfp_paused_for_session);
                        if let Ok(mut snap) = ctrl_bg.snapshot.lock() {
                            snap.config = eff;
                            snap.ui_state = ui_state.clone();
                        }
                        post_ui(hwnd_raw, WM_APP_REFRESH);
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
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            &mut alert_engine,
                            &mut cached_pct,
                            &last_airpods,
                            &mut last_applied_g703_led,
                            &mut g703_was_sleeping,
                            &mut g703_settler,
                            debug,
                        );
                        next_full_poll = Instant::now()
                            + Duration::from_secs(
                                effective_config(&base_cfg, &ui_state, hfp_paused_for_session)
                                    .poll_interval_secs,
                            );
                    }
                    Ok(WorkerCmd::ToggleBtDevice {
                        address,
                        name,
                        connect,
                    }) => {
                        // Chạy trên luồng phụ ngắn hạn để không làm treo worker (tối đa 8s khi connect).
                        let tx_done = tx_bt.clone();
                        std::thread::spawn(move || {
                            let _com = ComGuard::mta();
                            let res = if connect {
                                bluetooth::connect_and_switch_audio(address, &name, 8_000)
                            } else {
                                bluetooth::set_device_connected(address, false)
                            };
                            if let Err(e) = res
                                && debug
                            {
                                eprintln!("[bt-async] ToggleBtDevice({name}, {connect}) lỗi: {e}");
                            }
                            let _ = tx_done.send(WorkerCmd::RefreshNow);
                        });
                    }
                    Ok(WorkerCmd::SetAudioOutput(id)) => {
                        if let Err(e) = audio::set_default_output(&id)
                            && debug
                        {
                            eprintln!("[worker] SetAudioOutput lỗi: {e}");
                        }
                        refresh_audio_and_hfp(
                            &ctrl_bg,
                            hwnd_raw,
                            &base_cfg,
                            &ui_state,
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::SetAudioInput(id)) => {
                        let selected = ctrl_bg
                            .snapshot()
                            .audio_endpoints
                            .into_iter()
                            .find(|e| e.id == id);
                        match audio::set_default_input(&id) {
                            Ok(()) => {
                                if let Some(ep) = selected {
                                    apply_manual_mic_choice(
                                        &mut ui_state,
                                        &mut hfp_paused_for_session,
                                        &ep,
                                    );
                                    if !ep.is_hands_free {
                                        save_ui_state(&ui_state);
                                    }
                                    hfp_fail_streak = 0;
                                }
                            }
                            Err(e) => {
                                if debug {
                                    eprintln!("[worker] SetAudioInput lỗi: {e}");
                                }
                            }
                        }
                        refresh_audio_and_hfp(
                            &ctrl_bg,
                            hwnd_raw,
                            &base_cfg,
                            &ui_state,
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::ToggleHfpGuard) => {
                        let current =
                            effective_config(&base_cfg, &ui_state, hfp_paused_for_session)
                                .hfp_guard;
                        hfp_paused_for_session = false;
                        hfp_fail_streak = 0;
                        ui_state.hfp_guard = Some(!current);
                        save_ui_state(&ui_state);
                        refresh_audio_and_hfp(
                            &ctrl_bg,
                            hwnd_raw,
                            &base_cfg,
                            &ui_state,
                            hfp_paused_for_session,
                            &mut hfp_fail_streak,
                            debug,
                        );
                    }
                    Ok(WorkerCmd::ToggleTrayPin(dev_id)) => {
                        let cur = effective_config(&base_cfg, &ui_state, hfp_paused_for_session)
                            .tray_device;
                        ui_state.tray_device = if cur.as_deref() == Some(dev_id.as_str()) {
                            Some(String::new()) // trở về Tự động (thấp nhất)
                        } else {
                            Some(dev_id)
                        };
                        save_ui_state(&ui_state);
                        update_tray_pin_snapshot(
                            &ctrl_bg,
                            hwnd_raw,
                            &base_cfg,
                            &ui_state,
                            hfp_paused_for_session,
                        );
                    }
                    Ok(WorkerCmd::SetTrayDevice(dev_id)) => {
                        ui_state.tray_device = Some(dev_id.unwrap_or_default());
                        save_ui_state(&ui_state);
                        update_tray_pin_snapshot(
                            &ctrl_bg,
                            hwnd_raw,
                            &base_cfg,
                            &ui_state,
                            hfp_paused_for_session,
                        );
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

fn update_tray_pin_snapshot(
    ctrl: &AppController,
    hwnd_raw: isize,
    base_cfg: &Config,
    ui_state: &UiState,
    hfp_paused_for_session: bool,
) {
    let eff = effective_config(base_cfg, ui_state, hfp_paused_for_session);
    if let Ok(mut snap) = ctrl.snapshot.lock() {
        snap.tray = tray_summary::summarize_for(
            &snap.devices,
            eff.low_battery_pct,
            eff.tray_device.as_deref(),
        );
        snap.config = eff;
        snap.ui_state = ui_state.clone();
    }
    post_ui(hwnd_raw, WM_APP_REFRESH);
}

fn enforce_hfp(
    eff: &Config,
    endpoints: &[AudioEndpoint],
    fail_streak: &mut u32,
    debug: bool,
) -> bool {
    if *fail_streak >= 3 {
        return false;
    }
    let actions = audio::decide_hfp_actions(
        eff.hfp_guard,
        audio::is_internal_switch(),
        &eff.preferred_mic,
        endpoints,
    );
    if actions.is_empty() {
        *fail_streak = 0;
        return false;
    }

    let mut changed = false;
    if let Some(cap_id) = actions.restore_capture {
        if debug {
            eprintln!("[hfp-guard] khôi phục Mic về {cap_id}");
        }
        match audio::set_default_input(&cap_id) {
            Ok(()) => {
                *fail_streak = 0;
                changed = true;
            }
            Err(e) => {
                *fail_streak += 1;
                if debug {
                    eprintln!("[hfp-guard] khôi phục Mic lỗi: {e}");
                }
            }
        }
    }
    if let Some(ren_id) = actions.restore_comm_render {
        if debug {
            eprintln!("[hfp-guard] khôi phục Render eCommunications về {ren_id}");
        }
        match audio::set_default_comm_endpoint(&ren_id) {
            Ok(()) => {
                *fail_streak = 0;
                changed = true;
            }
            Err(e) => {
                *fail_streak += 1;
                if debug {
                    eprintln!("[hfp-guard] khôi phục Render eComm lỗi: {e}");
                }
            }
        }
    }
    changed
}

fn refresh_audio_and_hfp(
    ctrl: &AppController,
    hwnd_raw: isize,
    base_cfg: &Config,
    ui_state: &UiState,
    hfp_paused_for_session: bool,
    hfp_fail_streak: &mut u32,
    debug: bool,
) {
    let eff = effective_config(base_cfg, ui_state, hfp_paused_for_session);
    let mut eps = audio::list_endpoints().unwrap_or_default();
    if enforce_hfp(&eff, &eps, hfp_fail_streak, debug) {
        eps = audio::list_endpoints().unwrap_or(eps);
    }
    if let Ok(mut snap) = ctrl.snapshot.lock() {
        snap.audio_endpoints = eps;
        snap.config = eff;
        snap.ui_state = ui_state.clone();
    }
    post_ui(hwnd_raw, WM_APP_REFRESH);
}

fn fresh_airpods(last_airpods: &Option<(AirPodsReading, Instant)>) -> Option<&AirPodsReading> {
    let (r, ts) = last_airpods.as_ref()?;
    (ts.elapsed() < Duration::from_secs(300)).then_some(r)
}

fn is_airpods_name(name: &str) -> bool {
    name.to_lowercase().contains("airpods")
}

fn build_bt_battery_devices(
    bt_enabled: bool,
    bt_devices: &[BluetoothDevice],
    airpods_ble: Option<&AirPodsReading>,
    cached_pct: &mut HashMap<String, u8>,
) -> Vec<BatteryDevice> {
    let mut out = Vec::new();
    let mut matched_airpods_bt = false;

    for bt in bt_devices {
        if is_airpods_name(&bt.name) {
            matched_airpods_bt = true;
            if bt.connected || bt_enabled || airpods_ble.is_some() {
                let display_name = airpods_ble
                    .map(|r| r.model_name)
                    .unwrap_or("AirPods");
                let dev = apple_ble::to_battery_device(&bt.id, display_name, airpods_ble, bt.connected);
                if let Some(p) = dev.percent {
                    cached_pct.insert(dev.id.clone(), p);
                }
                out.push(dev);
            }
        } else if bt.connected {
            if let Some(p) = bt.battery_pct {
                cached_pct.insert(bt.id.clone(), p);
            }
            out.push(BatteryDevice {
                id: bt.id.clone(),
                name: bt.name.clone(),
                kind: DeviceKind::Audio,
                percent: bt.battery_pct,
                power: PowerState::Discharging,
                dpi: None,
                airpods: None,
                is_bluetooth: true,
            });
        }
    }

    if !matched_airpods_bt
        && let Some(r) = airpods_ble
    {
        out.push(apple_ble::to_battery_device(
            "airpods-ble",
            r.model_name,
            Some(r),
            false,
        ));
    }
    out
}

fn apply_airpods_update(
    ctrl: &AppController,
    hwnd_raw: isize,
    base_cfg: &Config,
    ui_state: &UiState,
    hfp_paused_for_session: bool,
    alert_engine: &mut AlertEngine,
    last_airpods: &Option<(AirPodsReading, Instant)>,
) {
    let eff = effective_config(base_cfg, ui_state, hfp_paused_for_session);
    let ble = fresh_airpods(last_airpods);
    let mut new_alerts = Vec::new();
    if let Ok(mut snap) = ctrl.snapshot.lock() {
        snap.devices.retain(|d| !d.is_bluetooth);
        let mut dummy = HashMap::new();
        let bt_devs = build_bt_battery_devices(snap.bt_enabled, &snap.bt_devices, ble, &mut dummy);
        snap.devices.extend(bt_devs);
        snap.tray = tray_summary::summarize_for(
            &snap.devices,
            eff.low_battery_pct,
            eff.tray_device.as_deref(),
        );
        new_alerts = alert_engine.evaluate_levels(&snap.devices, &eff.low_battery_levels);
    }
    post_ui(hwnd_raw, WM_APP_REFRESH);
    if !new_alerts.is_empty() {
        if let Ok(mut q) = ctrl.alerts.lock() {
            q.extend(new_alerts);
        }
        post_ui(hwnd_raw, WM_APP_ALERT);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_full_refresh(
    ctrl: &AppController,
    hwnd_raw: isize,
    base_cfg: &mut Config,
    cfg_mtime: &mut Option<SystemTime>,
    ui_state: &UiState,
    hfp_paused_for_session: bool,
    hfp_fail_streak: &mut u32,
    alert_engine: &mut AlertEngine,
    cached_pct: &mut HashMap<String, u8>,
    last_airpods: &Option<(AirPodsReading, Instant)>,
    last_applied_g703_led: &mut Option<G703LedMode>,
    g703_was_sleeping: &mut bool,
    g703_settler: &mut G703UnplugSettler,
    debug: bool,
) -> bool {
    maybe_reload_config(base_cfg, cfg_mtime);
    let eff = effective_config(base_cfg, ui_state, hfp_paused_for_session);

    let mut need_quick_recheck = false;
    let mut devices = Vec::new();
    if let Some(mut g703) = hid::poll_g703(
        &eff.g703_dpi_presets,
        cached_pct.get("g703").copied(),
        debug,
    ) {
        need_quick_recheck =
            g703_settler.apply(&mut g703, cached_pct.get("g703").copied(), Instant::now());
        if let Some(p) = g703.percent {
            cached_pct.insert(g703.id.clone(), p);
        }
        let awake = !matches!(g703.power, PowerState::Sleep | PowerState::Disconnected);
        if awake {
            if let Some(led_str) = eff.g703_led.as_deref()
                && let Some(mode) = G703LedMode::parse(led_str)
            {
                let resolved = mode.resolve_for_battery(g703.percent);
                if (*g703_was_sleeping || *last_applied_g703_led != Some(resolved))
                    && hid::set_g703_led(mode, g703.percent, debug).is_ok()
                {
                    *last_applied_g703_led = Some(resolved);
                }
            }
            *g703_was_sleeping = false;
        } else {
            *g703_was_sleeping = true;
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
    let ble = fresh_airpods(last_airpods);
    devices.extend(build_bt_battery_devices(
        bt_enabled,
        &bt_devices,
        ble,
        cached_pct,
    ));

    let mut eps = audio::list_endpoints().unwrap_or_default();
    if enforce_hfp(&eff, &eps, hfp_fail_streak, debug) {
        eps = audio::list_endpoints().unwrap_or(eps);
    }

    let tray = tray_summary::summarize_for(
        &devices,
        eff.low_battery_pct,
        eff.tray_device.as_deref(),
    );
    let new_alerts = alert_engine.evaluate_levels(&devices, &eff.low_battery_levels);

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
    need_quick_recheck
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
            tray_device: None,
            g703_led: None,
        };
        let eff = merge_config_with_state(&base, &st);
        assert_eq!(eff.low_battery_pct, 15);
        assert!(!eff.hfp_guard);
    }

    #[test]
    fn manual_hands_free_mic_pauses_session_only_without_persisting_false() {
        let mut st = UiState {
            hfp_guard: Some(true),
            preferred_mic: Some("LCS USB Audio".into()),
            tray_device: None,
            g703_led: None,
        };
        let mut paused = false;
        let hfp_ep = AudioEndpoint {
            id: "hfp".into(),
            name: "Headset (AirPods Hands-Free)".into(),
            is_input: true,
            is_default: false,
            is_default_comm: false,
            is_hands_free: true,
            is_bluetooth: true,
        };
        apply_manual_mic_choice(&mut st, &mut paused, &hfp_ep);
        assert!(paused);
        assert_eq!(st.hfp_guard, Some(true));

        let usb_ep = AudioEndpoint {
            id: "usb".into(),
            name: "Microphone (Desk USB)".into(),
            is_input: true,
            is_default: false,
            is_default_comm: false,
            is_hands_free: false,
            is_bluetooth: false,
        };
        apply_manual_mic_choice(&mut st, &mut paused, &usb_ep);
        assert!(!paused);
        assert_eq!(st.preferred_mic.as_deref(), Some("Microphone (Desk USB)"));
    }

    #[test]
    fn g703_unplug_settler_clamps_phantom_spike_and_requests_recheck() {
        let mut settler = G703UnplugSettler::default();
        let t0 = Instant::now();
        let mut dev = BatteryDevice {
            id: "g703".into(),
            name: "G703 LIGHTSPEED".into(),
            kind: DeviceKind::Mouse,
            percent: Some(62),
            power: PowerState::Charging,
            dpi: None,
            airpods: None,
            is_bluetooth: false,
        };
        assert!(!settler.apply(&mut dev, Some(62), t0));

        // Ngay lúc rút cáp (0.1s sau): điện áp bề mặt còn cao nên báo ảo 93% -> giữ 62% và hẹn đo lại
        dev.power = PowerState::Discharging;
        dev.percent = Some(93);
        assert!(settler.apply(&mut dev, Some(62), t0 + Duration::from_millis(100)));
        assert_eq!(dev.percent, Some(62));

        // Sau 5s điện áp đã ổn định về 63% -> nhận đúng 63%
        dev.percent = Some(63);
        assert!(!settler.apply(&mut dev, Some(62), t0 + Duration::from_secs(5)));
        assert_eq!(dev.percent, Some(63));
    }
}
