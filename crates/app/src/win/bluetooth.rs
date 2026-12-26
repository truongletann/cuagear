use std::ptr::null_mut;
use std::sync::Arc;

use cuagear_core::model::BluetoothDevice;
use cuagear_core::protocol::apple_ble::{self, APPLE_COMPANY_ID, AirPodsReading};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEManufacturerData, BluetoothLEScanningMode,
};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataReader;
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_SERVICE_DISABLE,
    BLUETOOTH_SERVICE_ENABLE, BluetoothFindDeviceClose, BluetoothFindFirstDevice,
    BluetoothFindNextDevice, BluetoothSetServiceState,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW,
    CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_SUCCESS,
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
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    // SAFETY: Truy vấn độ dài danh sách Device ID đang hiện diện của enumerator BTHENUM.
    let cr = unsafe { CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR(filter.as_ptr()), flags) };
    if cr != CR_SUCCESS || len <= 1 {
        return result;
    }

    let mut buf = vec![0u16; len as usize];
    // SAFETY: Bộ đệm có đúng len phần tử u16.
    let cr = unsafe { CM_Get_Device_ID_ListW(PCWSTR(filter.as_ptr()), &mut buf, flags) };
    if cr != CR_SUCCESS {
        return result;
    }

    let mut start = 0usize;
    while start < buf.len() && buf[start] != 0 {
        let Some(rel_end) = buf[start..].iter().position(|&c| c == 0) else {
            break;
        };
        let end = start + rel_end;
        let id_slice = &buf[start..=end];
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

pub struct AirPodsWatcherHandle {
    watcher: BluetoothLEAdvertisementWatcher,
}

impl Drop for AirPodsWatcherHandle {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
    }
}

/// Lắng nghe thụ động gói BLE Apple Continuity (`0x004C`) để đọc pin L / R / Case + sạc AirPods.
pub fn start_airpods_ble_watcher(
    on_reading: Arc<dyn Fn(AirPodsReading) + Send + Sync>,
    min_rssi: i16,
    debug: bool,
) -> Result<AirPodsWatcherHandle, String> {
    let watcher = BluetoothLEAdvertisementWatcher::new()
        .map_err(|e| format!("BluetoothLEAdvertisementWatcher::new lỗi: {e}"))?;
    let _ = watcher.SetScanningMode(BluetoothLEScanningMode::Passive);

    if let Ok(filter) = watcher.AdvertisementFilter()
        && let Ok(adv) = filter.Advertisement()
        && let Ok(list) = adv.ManufacturerData()
        && let Ok(apple) = BluetoothLEManufacturerData::new()
    {
        let _ = apple.SetCompanyId(APPLE_COMPANY_ID);
        let _ = list.Append(&apple);
    }

    let handler = TypedEventHandler::<
        BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementReceivedEventArgs,
    >::new(move |_sender, args| {
        let Some(args) = args.as_ref() else {
            return Ok(());
        };
        let rssi = args.RawSignalStrengthInDBm().unwrap_or(-127);
        let Ok(adv) = args.Advertisement() else {
            return Ok(());
        };
        let Ok(mdata_list) = adv.ManufacturerData() else {
            return Ok(());
        };
        for mdata in mdata_list {
            if mdata.CompanyId().ok() != Some(APPLE_COMPANY_ID) {
                continue;
            }
            let Ok(buf) = mdata.Data() else { continue };
            let Ok(len) = buf.Length() else { continue };
            if !(16..=64).contains(&len) {
                continue;
            }
            let Ok(reader) = DataReader::FromBuffer(&buf) else {
                continue;
            };
            let mut bytes = vec![0u8; len as usize];
            if reader.ReadBytes(&mut bytes).is_err() {
                continue;
            }
            if let Some(reading) = apple_ble::parse_continuity_payload(&bytes, rssi, min_rssi) {
                if debug {
                    eprintln!(
                        "[ble-airpods] {} rssi={} L={:?}(chg={}) R={:?}(chg={}) Case={:?}(chg={})",
                        reading.model_name,
                        reading.rssi,
                        reading.battery.left,
                        reading.battery.charging_left,
                        reading.battery.right,
                        reading.battery.charging_right,
                        reading.battery.case,
                        reading.battery.charging_case
                    );
                }
                (on_reading)(reading);
            }
        }
        Ok(())
    });

    watcher
        .Received(&handler)
        .map_err(|e| format!("BLE Watcher.Received lỗi: {e}"))?;
    watcher
        .Start()
        .map_err(|e| format!("BLE Watcher.Start lỗi: {e}"))?;
    Ok(AirPodsWatcherHandle { watcher })
}

/// Quét nhanh BLE AirPods trong `secs` giây để `cuagear probe` in kết quả sống.
pub fn probe_airpods_ble(secs: u64) -> Option<AirPodsReading> {
    let found = Arc::new(std::sync::Mutex::new(None::<AirPodsReading>));
    let found_cb = Arc::clone(&found);
    let _handle = start_airpods_ble_watcher(
        Arc::new(move |r| {
            if let Ok(mut g) = found_cb.lock() {
                *g = Some(r);
            }
        }),
        -85,
        false,
    )
    .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while std::time::Instant::now() < deadline {
        if found.lock().ok().and_then(|g| g.clone()).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    found.lock().ok().and_then(|g| g.clone())
}
