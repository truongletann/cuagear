use std::ptr::null_mut;

use cuagear_core::model::BluetoothDevice;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_SERVICE_DISABLE,
    BLUETOOTH_SERVICE_ENABLE, BluetoothFindDeviceClose, BluetoothFindFirstDevice,
    BluetoothFindNextDevice, BluetoothSetServiceState,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::DEVPROP_TYPE_BYTE;
use windows::Win32::Foundation::DEVPROPKEY;
use windows::core::{GUID, PCWSTR};

use super::wide;

/// DEVPKEY_Bluetooth_Battery = {104EA319-6EE2-4701-BD47-8DDBF425BBE5}, pid 2
const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
    pid: 2,
};

fn find_bt_radio() -> Result<Option<Radio>, String> {
    let op = Radio::GetRadiosAsync().map_err(|e| format!("GetRadiosAsync lỗi: {e}"))?;
    let radios = op.get().map_err(|e| format!("GetRadiosAsync lỗi: {e}"))?;
    for r in radios {
        if r.Kind().ok() == Some(RadioKind::Bluetooth) {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

pub fn radio_enabled() -> Result<bool, String> {
    let Some(radio) = find_bt_radio()? else {
        return Ok(false);
    };
    let state = radio.State().map_err(|e| format!("Radio.State lỗi: {e}"))?;
    Ok(state == RadioState::On)
}

pub fn set_radio_enabled(enabled: bool) -> Result<(), String> {
    let Some(radio) = find_bt_radio()? else {
        return Err("không tìm thấy bộ thu phát Bluetooth".into());
    };
    let target = if enabled {
        RadioState::On
    } else {
        RadioState::Off
    };
    let op = radio
        .SetStateAsync(target)
        .map_err(|e| format!("Radio.SetStateAsync lỗi: {e}"))?;
    let _ = op.get().map_err(|e| format!("Radio.SetStateAsync wait lỗi: {e}"))?;
    Ok(())
}

/// Standard Bluetooth AudioSink (A2DP) & Handsfree Service UUIDs.
const UUID_AUDIO_SINK: GUID = GUID::from_u128(0x0000110B_0000_1000_8000_00805F9B34FB);
const UUID_HANDSFREE: GUID = GUID::from_u128(0x0000111E_0000_1000_8000_00805F9B34FB);

pub fn set_device_connected(address: u64, connect: bool) -> Result<(), String> {
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    info.Address.Anonymous.ullLong = address;
    let flag = if connect {
        BLUETOOTH_SERVICE_ENABLE
    } else {
        BLUETOOTH_SERVICE_DISABLE
    };
    let mut any_ok = false;
    for uuid in [&UUID_AUDIO_SINK, &UUID_HANDSFREE] {
        // SAFETY: info.dwSize và địa chỉ Bluetooth hợp lệ; hRadio = None dùng tất cả radio.
        let rc = unsafe { BluetoothSetServiceState(None, &info, uuid, flag) };
        if rc == 0 {
            any_ok = true;
        }
    }
    if any_ok {
        Ok(())
    } else {
        Err("không thay đổi được trạng thái kết nối thiết bị Bluetooth".into())
    }
}

pub fn connect_and_switch_audio(
    address: u64,
    name_hint: &str,
    timeout_ms: u64,
) -> Result<(), String> {
    set_device_connected(address, true)?;
    let hint = name_hint.to_lowercase();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    while std::time::Instant::now() < deadline {
        if let Ok(eps) = super::audio::list_endpoints()
            && let Some(ep) = eps.iter().find(|e| {
                !e.is_input && !e.is_hands_free && e.name.to_lowercase().contains(&hint)
            })
        {
            return super::audio::set_default_output(&ep.id);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(())
}

pub fn list_paired_devices() -> Vec<BluetoothDevice> {
    let mut out = Vec::new();
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnUnknown: false.into(),
        fReturnConnected: true.into(),
        fIssueInquiry: false.into(),
        cTimeoutMultiplier: 0,
        hRadio: Default::default(),
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };

    // SAFETY: params và info đặt đúng dwSize; handle đóng bằng BluetoothFindDeviceClose.
    let Ok(hfind) = (unsafe { BluetoothFindFirstDevice(&params, &mut info) }) else {
        return out;
    };

    let pnp_batteries = read_pnp_bt_batteries();

    loop {
        let name_end = info
            .szName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szName.len());
        let name = String::from_utf16_lossy(&info.szName[..name_end]);
        // SAFETY: Anonymous union truy cập trường ullLong của BLUETOOTH_ADDRESS.
        let addr = unsafe { info.Address.Anonymous.ullLong };
        let addr_hex = format!("{addr:012X}");
        let connected = info.fConnected.as_bool();
        let battery_pct = if connected {
            pnp_batteries
                .iter()
                .find(|(inst, _)| inst.contains(&addr_hex))
                .map(|(_, pct)| *pct)
        } else {
            None
        };

        out.push(BluetoothDevice {
            id: format!("bt-{addr_hex}"),
            name,
            address: addr,
            connected,
            battery_pct,
        });

        // SAFETY: Tiếp tục duyệt thiết bị kế tiếp trên handle hợp lệ.
        if unsafe { BluetoothFindNextDevice(hfind, &mut info) }.is_err() {
            break;
        }
    }

    // SAFETY: Đóng handle tìm kiếm hợp lệ.
    unsafe {
        let _ = BluetoothFindDeviceClose(hfind);
    }
    out
}

fn read_pnp_bt_batteries() -> Vec<(String, u8)> {
    let mut result = Vec::new();
    let mut len = 0u32;
    let filter = wide("BTHENUM");
    // SAFETY: Truy vấn độ dài danh sách Device ID của enumerator BTHENUM.
    let cr = unsafe {
        CM_Get_Device_ID_List_SizeW(
            &mut len,
            PCWSTR(filter.as_ptr()),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT.0,
        )
    };
    if cr != CR_SUCCESS || len <= 1 {
        return result;
    }

    let mut buf = vec![0u16; len as usize];
    // SAFETY: Bộ đệm có đúng len phần tử u16.
    let cr = unsafe {
        CM_Get_Device_ID_ListW(
            PCWSTR(filter.as_ptr()),
            &mut buf,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT.0,
        )
    };
    if cr != CR_SUCCESS {
        return result;
    }

    let mut start = 0usize;
    while start < buf.len() && buf[start] != 0 {
        let end = buf[start..]
            .iter()
            .position(|&c| c == 0)
            .map(|p| start + p)
            .unwrap_or(buf.len());
        let id_slice = &buf[start..=end.min(buf.len() - 1)];
        let id_str = String::from_utf16_lossy(&buf[start..end]).to_uppercase();

        let mut devinst = 0u32;
        // SAFETY: id_slice kết thúc bằng NUL; đọc DEVPKEY_Bluetooth_Battery kiểu BYTE.
        let cr_loc = unsafe {
            CM_Locate_DevNodeW(
                &mut devinst,
                PCWSTR(id_slice.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if cr_loc == CR_SUCCESS {
            let mut prop_type = windows::Win32::Devices::Properties::DEVPROPTYPE(0);
            let mut val = 0u8;
            let mut size = 1u32;
            // SAFETY: Bộ đệm 1 byte phù hợp truy vấn DEVPROP_TYPE_BYTE.
            let cr_prop = unsafe {
                CM_Get_DevNode_PropertyW(
                    devinst,
                    &DEVPKEY_BLUETOOTH_BATTERY,
                    &mut prop_type,
                    Some(&mut val as *mut u8),
                    &mut size,
                    0,
                )
            };
            if cr_prop == CR_SUCCESS && prop_type == DEVPROP_TYPE_BYTE && val <= 100 {
                result.push((id_str, val));
            }
        }
        start = end + 1;
    }

    let _ = null_mut::<u8>();
    result
}
