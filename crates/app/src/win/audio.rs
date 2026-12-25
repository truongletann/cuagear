use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use cuagear_core::model::AudioEndpoint;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eCapture,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, HRESULT, IUnknown, PCWSTR, implement};

use super::{ComGuard, wide};

static SUPPRESS_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn is_internal_switch() -> bool {
    now_ms() < SUPPRESS_UNTIL_MS.load(Ordering::SeqCst)
}

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

/// Vtable tối giản cho COM interface không tài liệu hóa `IPolicyConfig` (Win7/10/11).
/// Slot 0..2 = IUnknown, slot 3..12 = các hàm định dạng/property, slot 13 = SetDefaultEndpoint.
#[repr(C)]
struct IPolicyConfigVtbl {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _reserved: [*const c_void; 10],
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
}

fn call_set_default_endpoint(endpoint_id: &str, roles: &[ERole]) -> Result<(), String> {
    let _com = ComGuard::mta();
    // SAFETY: Tạo CPolicyConfigClient qua COM; truy vấn IID_IPOLICY_CONFIG để gọi slot 13.
    let unk: IUnknown = unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
        .map_err(|e| format!("CoCreateInstance(CPolicyConfigClient) lỗi: {e}"))?;

    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: QueryInterface lấy con trỏ IPolicyConfig; đảm bảo gọi release trước khi thoát.
    let hr = unsafe {
        let vtbl = *(windows::core::Interface::as_raw(&unk) as *const *const *const c_void);
        let qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
            std::mem::transmute(*vtbl);
        qi(
            windows::core::Interface::as_raw(&unk),
            &IID_IPOLICY_CONFIG,
            &mut raw,
        )
    };
    if hr.is_err() || raw.is_null() {
        return Err(format!("QueryInterface(IPolicyConfig) lỗi: {hr:?}"));
    }

    SUPPRESS_UNTIL_MS.store(now_ms().saturating_add(700), Ordering::SeqCst);
    let wid = wide(endpoint_id);
    let mut result = Ok(());
    // SAFETY: `raw` là con trỏ IPolicyConfig hợp lệ vừa QueryInterface; `wid` sống hết vòng lặp.
    unsafe {
        let vtbl = &*(*(raw as *const *const IPolicyConfigVtbl));
        for &role in roles {
            let hr = (vtbl.set_default_endpoint)(raw, PCWSTR(wid.as_ptr()), role);
            if hr.is_err() {
                result = Err(format!("SetDefaultEndpoint({role:?}) lỗi: {hr:?}"));
                break;
            }
        }
        (vtbl.release)(raw);
    }
    SUPPRESS_UNTIL_MS.store(now_ms().saturating_add(700), Ordering::SeqCst);
    result
}

pub fn set_default_output(endpoint_id: &str) -> Result<(), String> {
    call_set_default_endpoint(endpoint_id, &[eConsole, eMultimedia, eCommunications])
}

pub fn set_default_input(endpoint_id: &str) -> Result<(), String> {
    call_set_default_endpoint(endpoint_id, &[eConsole, eMultimedia, eCommunications])
}

pub fn set_default_comm_endpoint(endpoint_id: &str) -> Result<(), String> {
    call_set_default_endpoint(endpoint_id, &[eCommunications])
}

fn get_device_id(dev: &IMMDevice) -> Option<String> {
    // SAFETY: GetId trả về PWSTR cấp phát bằng CoTaskMem; giải phóng ngay sau khi chuyển String.
    unsafe {
        let pwstr = dev.GetId().ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast()));
        s
    }
}

fn get_device_name(dev: &IMMDevice) -> String {
    // SAFETY: Mở property store chỉ đọc để lấy PKEY_Device_FriendlyName.
    unsafe {
        let Ok(store) = dev.OpenPropertyStore(STGM_READ) else {
            return String::from("(Audio)");
        };
        let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) else {
            return String::from("(Audio)");
        };
        prop.to_string()
    }
}

fn default_id(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<String> {
    // SAFETY: Gọi COM trên enumerator hợp lệ.
    let dev = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.ok()?;
    get_device_id(&dev)
}

pub fn list_endpoints() -> Result<Vec<AudioEndpoint>, String> {
    let _com = ComGuard::mta();
    // SAFETY: Khởi tạo MMDeviceEnumerator trong ngữ cảnh COM đã init.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("CoCreateInstance(MMDeviceEnumerator) lỗi: {e}"))?;

    let mut out = Vec::new();
    for &(flow, is_input) in &[(eRender, false), (eCapture, true)] {
        let def_console = default_id(&enumerator, flow, eConsole);
        let def_comm = default_id(&enumerator, flow, eCommunications);
        // SAFETY: Liệt kê các audio endpoint đang hoạt động.
        let Ok(col) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else {
            continue;
        };
        // SAFETY: Đọc số phần tử trong collection.
        let count = unsafe { col.GetCount() }.unwrap_or(0);
        for i in 0..count {
            // SAFETY: i < count.
            let Ok(dev) = (unsafe { col.Item(i) }) else {
                continue;
            };
            let Some(id) = get_device_id(&dev) else {
                continue;
            };
            let name = get_device_name(&dev);
            let lower = name.to_lowercase();
            let is_hands_free = lower.contains("hands-free") || lower.contains("ag audio");
            let is_bluetooth = is_hands_free
                || lower.contains("bluetooth")
                || lower.contains("airpods")
                || lower.contains("stereo");

            out.push(AudioEndpoint {
                is_default: def_console.as_deref() == Some(id.as_str()),
                is_default_comm: def_comm.as_deref() == Some(id.as_str()),
                id,
                name,
                is_input,
                is_hands_free,
                is_bluetooth,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HfpActions {
    pub restore_capture: Option<String>,
    pub restore_comm_render: Option<String>,
}

impl HfpActions {
    pub fn is_empty(&self) -> bool {
        self.restore_capture.is_none() && self.restore_comm_render.is_none()
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HfpAction {
    None,
    RestoreCapture(String),
    RestoreCommRender(String),
}

pub fn decide_hfp_actions(
    guard_enabled: bool,
    internal_switch: bool,
    preferred_mic: &str,
    endpoints: &[AudioEndpoint],
) -> HfpActions {
    let mut out = HfpActions::default();
    if !guard_enabled || internal_switch {
        return out;
    }

    let capture_on_hfp = endpoints
        .iter()
        .any(|e| e.is_input && e.is_hands_free && (e.is_default || e.is_default_comm));
    if capture_on_hfp {
        let pref_lower = preferred_mic.to_lowercase();
        let target = endpoints
            .iter()
            .find(|e| {
                e.is_input
                    && !e.is_hands_free
                    && !pref_lower.is_empty()
                    && e.name.to_lowercase().contains(&pref_lower)
            })
            .or_else(|| endpoints.iter().find(|e| e.is_input && !e.is_hands_free));
        if let Some(mic) = target {
            out.restore_capture = Some(mic.id.clone());
        }
    }

    let comm_render_on_hfp = endpoints
        .iter()
        .any(|e| !e.is_input && e.is_hands_free && e.is_default_comm);
    if comm_render_on_hfp {
        let target = endpoints
            .iter()
            .find(|e| !e.is_input && !e.is_hands_free && e.is_default)
            .or_else(|| endpoints.iter().find(|e| !e.is_input && !e.is_hands_free));
        if let Some(render) = target {
            out.restore_comm_render = Some(render.id.clone());
        }
    }

    out
}

#[cfg(test)]
pub fn decide_hfp_action(
    guard_enabled: bool,
    internal_switch: bool,
    preferred_mic: &str,
    endpoints: &[AudioEndpoint],
) -> HfpAction {
    let a = decide_hfp_actions(guard_enabled, internal_switch, preferred_mic, endpoints);
    if let Some(id) = a.restore_capture {
        HfpAction::RestoreCapture(id)
    } else if let Some(id) = a.restore_comm_render {
        HfpAction::RestoreCommRender(id)
    } else {
        HfpAction::None
    }
}

#[implement(IMMNotificationClient)]
struct AudioCallback {
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for AudioCallback_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _new_state: DEVICE_STATE) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        _flow: EDataFlow,
        _role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        if !is_internal_switch() {
            (self.on_change)();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

pub struct AudioWatcherHandle {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Drop for AudioWatcherHandle {
    fn drop(&mut self) {
        // SAFETY: Hủy đăng ký callback đã đăng ký thành công trong start_audio_watcher.
        unsafe {
            let _ = self.enumerator.UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

pub fn start_audio_watcher(
    on_change: Arc<dyn Fn() + Send + Sync>,
) -> Result<AudioWatcherHandle, String> {
    // SAFETY: Caller (worker thread) đã gọi ComGuard::mta().
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("AudioWatcher CoCreateInstance lỗi: {e}"))?;
    let client: IMMNotificationClient = AudioCallback { on_change }.into();
    // SAFETY: Đăng ký notification callback sống cùng AudioWatcherHandle.
    unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
        .map_err(|e| format!("RegisterEndpointNotificationCallback lỗi: {e}"))?;
    Ok(AudioWatcherHandle { enumerator, client })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(
        id: &str,
        name: &str,
        is_input: bool,
        is_default: bool,
        is_default_comm: bool,
        is_hands_free: bool,
    ) -> AudioEndpoint {
        AudioEndpoint {
            id: id.into(),
            name: name.into(),
            is_input,
            is_default,
            is_default_comm,
            is_hands_free,
            is_bluetooth: is_hands_free,
        }
    }

    #[test]
    fn ignores_when_guard_disabled_or_internal_switch() {
        let eps = vec![
            ep("hfp-in", "Headset (AirPods Hands-Free)", true, true, true, true),
            ep("lcs", "Microphone (LCS USB Audio)", true, false, false, false),
        ];
        assert_eq!(
            decide_hfp_action(false, false, "LCS USB Audio", &eps),
            HfpAction::None
        );
        assert_eq!(
            decide_hfp_action(true, true, "LCS USB Audio", &eps),
            HfpAction::None
        );
    }

    #[test]
    fn restores_preferred_mic_when_capture_switches_to_hands_free() {
        let eps = vec![
            ep("hfp-in", "Headset (AirPods Hands-Free)", true, true, true, true),
            ep("lcs", "Microphone (LCS USB Audio)", true, false, false, false),
            ep("other", "Webcam Mic", true, false, false, false),
        ];
        assert_eq!(
            decide_hfp_action(true, false, "LCS USB Audio", &eps),
            HfpAction::RestoreCapture("lcs".into())
        );
    }

    #[test]
    fn falls_back_to_first_non_hfp_mic_when_preferred_unplugged() {
        let eps = vec![
            ep("hfp-in", "Headset (AirPods Hands-Free)", true, false, true, true),
            ep("cam", "Webcam Mic", true, false, false, false),
        ];
        assert_eq!(
            decide_hfp_action(true, false, "LCS USB Audio", &eps),
            HfpAction::RestoreCapture("cam".into())
        );

        let only_hfp = vec![ep(
            "hfp-in",
            "Headset (AirPods Hands-Free)",
            true,
            true,
            true,
            true,
        )];
        assert_eq!(
            decide_hfp_action(true, false, "LCS USB Audio", &only_hfp),
            HfpAction::None
        );
    }

    #[test]
    fn restores_stereo_render_when_comm_render_switches_to_hands_free() {
        let eps = vec![
            ep("stereo", "Headphones (AirPods 3 Stereo)", false, true, false, false),
            ep("hfp-out", "Headset (AirPods Hands-Free AG Audio)", false, false, true, true),
            ep("lcs", "Microphone (LCS USB Audio)", true, true, true, false),
        ];
        assert_eq!(
            decide_hfp_action(true, false, "LCS USB Audio", &eps),
            HfpAction::RestoreCommRender("stereo".into())
        );
    }

    #[test]
    fn restores_capture_and_comm_render_simultaneously() {
        let eps = vec![
            ep("stereo", "Headphones (AirPods 3 Stereo)", false, true, false, false),
            ep("hfp-out", "Headset (AirPods Hands-Free AG Audio)", false, false, true, true),
            ep("hfp-in", "Headset (AirPods Hands-Free)", true, true, true, true),
            ep("lcs", "Microphone (LCS USB Audio)", true, false, false, false),
        ];
        let actions = decide_hfp_actions(true, false, "LCS USB Audio", &eps);
        assert_eq!(actions.restore_capture.as_deref(), Some("lcs"));
        assert_eq!(actions.restore_comm_render.as_deref(), Some("stereo"));
    }
}
