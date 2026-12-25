use cuagear_core::model::AudioEndpoint;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
    eCommunications, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};

use super::ComGuard;

fn get_device_id(dev: &IMMDevice) -> Option<String> {
    // SAFETY: GetId trả về PWSTR cấp phát bằng CoTaskMem; chuyển đổi rồi giải phóng an toàn qua to_string().
    unsafe {
        let pwstr = dev.GetId().ok()?;
        let s = pwstr.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast()));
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

fn default_id(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, role: windows::Win32::Media::Audio::ERole) -> Option<String> {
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
