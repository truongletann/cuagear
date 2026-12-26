use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::ptr::null_mut;

use cuagear_core::model::{BatteryDevice, DeviceKind, DpiState, G703LedMode, PowerState};
use cuagear_core::protocol::{hidpp, monsgeek};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature, HidP_GetCaps,
    HIDP_STATUS_SUCCESS,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::PCWSTR;

use super::wide;

#[derive(Debug, Clone)]
pub struct HidDeviceInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub output_len: u16,
    pub feature_len: u16,
    pub product: String,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle hợp lệ do CreateFileW/CreateEventW trả về.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub fn enumerate_hid() -> Vec<HidDeviceInfo> {
    let mut out = Vec::new();
    // SAFETY: HidD_GetHidGuid ghi GUID vào biến cục bộ.
    let guid = unsafe { HidD_GetHidGuid() };
    // SAFETY: Lấy danh sách device interface HID hiện có; sẽ giải phóng bằng SetupDiDestroyDeviceInfoList.
    let Ok(dev_info) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&guid),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return out;
    };

    let mut idx = 0u32;
    loop {
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: dev_info hợp lệ, iface.cbSize đặt đúng.
        let ok = unsafe { SetupDiEnumDeviceInterfaces(dev_info, None, &guid, idx, &mut iface) };
        if ok.is_err() {
            break;
        }
        idx += 1;

        let mut req_size = 0u32;
        // SAFETY: Lần gọi 1 chỉ truy vấn kích thước cần thiết.
        let _ = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &iface,
                None,
                0,
                Some(&mut req_size),
                None,
            )
        };
        if req_size < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
            continue;
        }

        let mut buf = vec![0u32; (req_size as usize).div_ceil(size_of::<u32>())];
        let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: Bộ đệm căn lề 4 byte (u32) đủ req_size byte; đặt cbSize theo chuẩn Win32.
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        // SAFETY: Truy vấn đường dẫn thiết bị vào bộ đệm đã cấp phát.
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &iface,
                Some(detail),
                req_size,
                None,
                None,
            )
        }
        .is_err()
        {
            continue;
        }

        // SAFETY: Giới hạn quét NUL theo req_size để không bao giờ đọc vượt bộ đệm.
        let path_w = unsafe {
            let ptr = std::ptr::addr_of!((*detail).DevicePath).cast::<u16>();
            let offset = (ptr as usize).saturating_sub(detail as usize);
            let max_u16 = (req_size as usize).saturating_sub(offset) / size_of::<u16>();
            let slice = std::slice::from_raw_parts(ptr, max_u16);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max_u16);
            &slice[..len]
        };
        let path = OsString::from_wide(path_w).to_string_lossy().into_owned();

        if let Some(info) = inspect_hid_path(&path) {
            out.push(info);
        }
    }

    // SAFETY: Giải phóng dev_info đã tạo thành công ở trên.
    unsafe {
        let _ = SetupDiDestroyDeviceInfoList(dev_info);
    }
    out
}

fn inspect_hid_path(path: &str) -> Option<HidDeviceInfo> {
    let wpath = wide(path);
    // SAFETY: Mở thiết bị với access 0 chỉ để đọc thuộc tính & HID caps.
    let h = unsafe {
        CreateFileW(
            PCWSTR(wpath.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok()?;
    let _guard = OwnedHandle(h);

    let mut attrs = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    // SAFETY: h là HID handle hợp lệ, attrs.Size đã gán.
    if unsafe { !HidD_GetAttributes(h, &mut attrs) } {
        return None;
    }

    let mut pp = windows::Win32::Devices::HumanInterfaceDevice::PHIDP_PREPARSED_DATA::default();
    let mut caps = HIDP_CAPS::default();
    // SAFETY: Lấy preparsed data rồi giải phóng ngay sau HidP_GetCaps.
    unsafe {
        if HidD_GetPreparsedData(h, &mut pp) {
            let _ = HidP_GetCaps(pp, &mut caps) == HIDP_STATUS_SUCCESS;
            let _ = HidD_FreePreparsedData(pp);
        }
    }

    let mut prod_buf = [0u16; 128];
    // SAFETY: prod_buf có kích thước byte chính xác.
    let product = unsafe {
        if HidD_GetProductString(h, prod_buf.as_mut_ptr().cast(), (prod_buf.len() * 2) as u32) {
            let end = prod_buf.iter().position(|&c| c == 0).unwrap_or(prod_buf.len());
            String::from_utf16_lossy(&prod_buf[..end])
        } else {
            String::new()
        }
    };

    Some(HidDeviceInfo {
        path: path.to_string(),
        vid: attrs.VendorID,
        pid: attrs.ProductID,
        usage_page: caps.UsagePage,
        usage: caps.Usage,
        input_len: caps.InputReportByteLength,
        output_len: caps.OutputReportByteLength,
        feature_len: caps.FeatureReportByteLength,
        product,
    })
}

fn open_rw(path: &str, overlapped: bool) -> Result<OwnedHandle, String> {
    let wpath = wide(path);
    let flags = if overlapped {
        FILE_FLAG_OVERLAPPED
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    // SAFETY: Mở thiết bị HID chia sẻ read/write để gửi nhận report.
    let h = unsafe {
        CreateFileW(
            PCWSTR(wpath.as_ptr()),
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    }
    .map_err(|e| format!("không mở được HID {path}: {e}"))?;
    if h == INVALID_HANDLE_VALUE {
        return Err(format!("handle không hợp lệ: {path}"));
    }
    Ok(OwnedHandle(h))
}

fn hid_write_overlapped(h: HANDLE, data: &[u8], timeout_ms: u32) -> Result<(), String> {
    // SAFETY: Tạo manual-reset event cho OVERLAPPED I/O.
    let ev = OwnedHandle(
        unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|e| format!("CreateEventW lỗi: {e}"))?,
    );
    let mut ov = OVERLAPPED {
        hEvent: ev.0,
        ..Default::default()
    };
    let mut written = 0u32;
    // SAFETY: Bộ đệm data và ov sống đến khi hoàn tất hoặc CancelIoEx xong.
    let res = unsafe { WriteFile(h, Some(data), Some(&mut written), Some(&mut ov)) };
    if res.is_err() {
        // SAFETY: Kiểm tra ERROR_IO_PENDING ngay sau WriteFile.
        if unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err("WriteFile thất bại".into());
        }
        // SAFETY: Chờ I/O hoàn tất trong giới hạn timeout_ms.
        let wait = unsafe { WaitForSingleObject(ev.0, timeout_ms) };
        if wait != WAIT_OBJECT_0 {
            // SAFETY: Hủy I/O đang treo và chờ kernel thả ov trước khi rời hàm.
            unsafe {
                let _ = CancelIoEx(h, Some(&ov));
                let _ = GetOverlappedResult(h, &ov, &mut written, true);
            }
            return Err("WriteFile quá hạn".into());
        }
        // SAFETY: Event đã signal, lấy kết quả ghi.
        unsafe { GetOverlappedResult(h, &ov, &mut written, false) }
            .map_err(|e| format!("GetOverlappedResult(write) lỗi: {e}"))?;
    }
    Ok(())
}

fn hid_read_overlapped(h: HANDLE, buf: &mut [u8], timeout_ms: u32) -> Option<usize> {
    // SAFETY: Tạo manual-reset event cho OVERLAPPED ReadFile.
    let ev = OwnedHandle(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?);
    let mut ov = OVERLAPPED {
        hEvent: ev.0,
        ..Default::default()
    };
    let mut read = 0u32;
    // SAFETY: Bộ đệm buf và ov sống tới khi đọc xong hoặc CancelIoEx hoàn tất.
    let res = unsafe { ReadFile(h, Some(buf), Some(&mut read), Some(&mut ov)) };
    if res.is_err() {
        // SAFETY: Kiểm tra ERROR_IO_PENDING ngay sau ReadFile.
        if unsafe { GetLastError() } != ERROR_IO_PENDING {
            return None;
        }
        // SAFETY: Chờ tối đa timeout_ms.
        let wait = unsafe { WaitForSingleObject(ev.0, timeout_ms) };
        if wait != WAIT_OBJECT_0 {
            // SAFETY: Hủy I/O và đồng bộ hóa trước khi hủy bộ đệm buf/ov trên stack.
            unsafe {
                let _ = CancelIoEx(h, Some(&ov));
                let _ = GetOverlappedResult(h, &ov, &mut read, true);
            }
            return None;
        }
        // SAFETY: Event đã signal.
        unsafe { GetOverlappedResult(h, &ov, &mut read, false) }.ok()?;
    }
    Some(read as usize)
}

fn hidpp_exchange(
    h_short: HANDLE,
    h_long: Option<HANDLE>,
    req: [u8; 7],
    timeout_ms: u32,
) -> Option<Vec<u8>> {
    hid_write_overlapped(h_short, &req, timeout_ms).ok()?;
    let expected_dev = req[1];
    let expected_feat = req[2];
    let expected_fn_sw = req[3];

    // G703 trả lời trên report long (20B) hoặc short (7B) tùy feature.
    // Chỉ lặp tối đa 4 lần nếu nhận frame lệch (notification); nếu timeout hoàn toàn thì thoát ngay
    // để không làm treo worker khi chuột đang ngủ.
    let mut short_buf = [0u8; 7];
    let mut long_buf = [0u8; 20];
    for _ in 0..4 {
        let mut saw_any = false;
        if let Some(hl) = h_long
            && let Some(n) = hid_read_overlapped(hl, &mut long_buf, timeout_ms)
        {
            saw_any = true;
            if n >= 7
                && (long_buf[1] == expected_dev || expected_dev == 0xFF)
                && (long_buf[2] == expected_feat && long_buf[3] == expected_fn_sw
                    || long_buf[2] == 0x8F
                    || long_buf[2] == 0xFF)
            {
                return Some(long_buf[..n].to_vec());
            }
        }
        if let Some(n) = hid_read_overlapped(h_short, &mut short_buf, timeout_ms / 2) {
            saw_any = true;
            if n >= 7
                && (short_buf[1] == expected_dev || expected_dev == 0xFF)
                && (short_buf[2] == expected_feat && short_buf[3] == expected_fn_sw
                    || short_buf[2] == 0x8F
                    || short_buf[2] == 0xFF)
            {
                return Some(short_buf[..n].to_vec());
            }
        }
        if !saw_any {
            break;
        }
    }
    None
}

fn hidpp_exchange_long(
    h_long: HANDLE,
    h_short: HANDLE,
    req: [u8; 20],
    timeout_ms: u32,
) -> Option<Vec<u8>> {
    hid_write_overlapped(h_long, &req, timeout_ms).ok()?;
    let expected_dev = req[1];
    let expected_feat = req[2];
    let expected_fn_sw = req[3];

    let mut long_buf = [0u8; 20];
    let mut short_buf = [0u8; 7];
    for _ in 0..4 {
        let mut saw_any = false;
        if let Some(n) = hid_read_overlapped(h_long, &mut long_buf, timeout_ms) {
            saw_any = true;
            if n >= 7
                && (long_buf[1] == expected_dev || expected_dev == 0xFF)
                && (long_buf[2] == expected_feat && long_buf[3] == expected_fn_sw
                    || long_buf[2] == 0x8F
                    || long_buf[2] == 0xFF)
            {
                return Some(long_buf[..n].to_vec());
            }
        }
        if let Some(n) = hid_read_overlapped(h_short, &mut short_buf, timeout_ms / 2) {
            saw_any = true;
            if n >= 7
                && (short_buf[1] == expected_dev || expected_dev == 0xFF)
                && (short_buf[2] == expected_feat && short_buf[3] == expected_fn_sw
                    || short_buf[2] == 0x8F
                    || short_buf[2] == 0xFF)
            {
                return Some(short_buf[..n].to_vec());
            }
        }
        if !saw_any {
            break;
        }
    }
    None
}

fn query_g703_on_pid(
    all: &[HidDeviceInfo],
    pid: u16,
    dev_idx: u8,
    dpi_presets: &[u16],
    cached_pct: Option<u8>,
    debug: bool,
) -> Option<BatteryDevice> {
    let short_dev = all.iter().find(|d| {
        d.vid == hidpp::VID_LOGITECH
            && d.pid == pid
            && d.usage_page == hidpp::USAGE_PAGE_HIDPP
            && d.usage == 0x0001
    })?;
    let long_dev = all.iter().find(|d| {
        d.vid == hidpp::VID_LOGITECH
            && d.pid == pid
            && d.usage_page == hidpp::USAGE_PAGE_HIDPP
            && d.usage == 0x0002
    });

    let h_short = open_rw(&short_dev.path, true).ok()?;
    let h_long = long_dev.and_then(|d| open_rw(&d.path, true).ok());
    let hl = h_long.as_ref().map(|h| h.0);

    // 1. Thử Unified Battery (0x1004) -> Battery Status (0x1000) -> Battery Voltage (0x1001).
    // Nếu ngay truy vấn đầu tiên bị timeout (không có phản hồi nào) thì chuột đang ngủ → thoát nhanh.
    let mut battery: Option<hidpp::HidppBattery> = None;
    let mut timed_out = false;
    for &(feat_id, func_id) in &[
        (hidpp::FEAT_UNIFIED_BATTERY, 0x01u8),
        (hidpp::FEAT_BATTERY_STATUS, 0x00u8),
        (hidpp::FEAT_BATTERY_VOLTAGE, 0x00u8),
    ] {
        let Some(resp) = hidpp_exchange(
            h_short.0,
            hl,
            hidpp::build_get_feature_index(dev_idx, feat_id),
            160,
        ) else {
            timed_out = true;
            break;
        };
        if debug {
            eprintln!("[hidpp pid={pid:04X}] feat {feat_id:04X} idx resp: {resp:02X?}");
        }
        let Some(fidx) = hidpp::parse_feature_index(&resp) else {
            continue;
        };
        let Some(bresp) = hidpp_exchange(
            h_short.0,
            hl,
            hidpp::build_short_request(dev_idx, fidx, func_id, [0, 0, 0]),
            160,
        ) else {
            timed_out = true;
            break;
        };
        if debug {
            eprintln!("[hidpp pid={pid:04X}] battery {feat_id:04X} resp: {bresp:02X?}");
        }
        battery = match feat_id {
            hidpp::FEAT_UNIFIED_BATTERY => hidpp::parse_unified_battery(&bresp),
            hidpp::FEAT_BATTERY_STATUS => hidpp::parse_battery_status(&bresp),
            hidpp::FEAT_BATTERY_VOLTAGE => hidpp::parse_battery_voltage(&bresp),
            _ => None,
        };
        if battery.is_some() {
            break;
        }
    }

    // 2. Đọc DPI hiện tại (0x2201) chỉ khi chuột còn thức
    let mut dpi = None;
    if !timed_out
        && let Some(resp) = hidpp_exchange(
            h_short.0,
            hl,
            hidpp::build_get_feature_index(dev_idx, hidpp::FEAT_ADJUSTABLE_DPI),
            160,
        )
        && let Some(fidx) = hidpp::parse_feature_index(&resp)
        && let Some(dresp) = hidpp_exchange(h_short.0, hl, hidpp::build_get_dpi(dev_idx, fidx), 160)
        && let Some(cur) = hidpp::parse_current_dpi(&dresp)
    {
        if debug {
            eprintln!("[hidpp pid={pid:04X}] dpi={cur}");
        }
        dpi = Some(DpiState {
            current: cur,
            presets: dpi_presets.to_vec(),
        });
    }

    match battery {
        Some(b) => Some(BatteryDevice {
            id: "g703".to_string(),
            name: "G703 LIGHTSPEED".to_string(),
            kind: DeviceKind::Mouse,
            percent: Some(b.percent),
            power: b.power,
            dpi,
            airpods: None,
            is_bluetooth: false,
        }),
        None => Some(BatteryDevice {
            id: "g703".to_string(),
            name: "G703 LIGHTSPEED".to_string(),
            kind: DeviceKind::Mouse,
            percent: cached_pct,
            power: PowerState::Sleep,
            dpi,
            airpods: None,
            is_bluetooth: false,
        }),
    }
}

pub fn poll_g703(
    dpi_presets: &[u16],
    cached_pct: Option<u8>,
    debug: bool,
) -> Option<BatteryDevice> {
    let all = enumerate_hid();
    let wired = query_g703_on_pid(
        &all,
        hidpp::PID_G703_WIRED,
        0xFF,
        dpi_presets,
        cached_pct,
        debug,
    );
    let receiver = if wired.is_some() {
        None
    } else {
        query_g703_on_pid(
            &all,
            hidpp::PID_G703_RECEIVER,
            0x01,
            dpi_presets,
            cached_pct,
            debug,
        )
    };
    hidpp::dedup_g703(wired, receiver)
}

pub fn set_g703_dpi(dpi: u16) -> Result<(), String> {
    let all = enumerate_hid();
    for &(pid, dev_idx) in &[
        (hidpp::PID_G703_WIRED, 0xFFu8),
        (hidpp::PID_G703_RECEIVER, 0x01u8),
    ] {
        let Some(short_dev) = all.iter().find(|d| {
            d.vid == hidpp::VID_LOGITECH
                && d.pid == pid
                && d.usage_page == hidpp::USAGE_PAGE_HIDPP
                && d.usage == 0x0001
        }) else {
            continue;
        };
        let long_dev = all.iter().find(|d| {
            d.vid == hidpp::VID_LOGITECH
                && d.pid == pid
                && d.usage_page == hidpp::USAGE_PAGE_HIDPP
                && d.usage == 0x0002
        });
        let Ok(h_short) = open_rw(&short_dev.path, true) else {
            continue;
        };
        let h_long = long_dev.and_then(|d| open_rw(&d.path, true).ok());
        let hl = h_long.as_ref().map(|h| h.0);

        if let Some(resp) = hidpp_exchange(
            h_short.0,
            hl,
            hidpp::build_get_feature_index(dev_idx, hidpp::FEAT_ADJUSTABLE_DPI),
            200,
        ) && let Some(fidx) = hidpp::parse_feature_index(&resp)
            && hidpp_exchange(h_short.0, hl, hidpp::build_set_dpi(dev_idx, fidx, dpi), 200)
                .is_some()
        {
            return Ok(());
        }
    }
    Err("không đổi được DPI G703 (chuột đang ngủ hoặc chưa kết nối)".into())
}

pub fn set_g703_led(
    mode: G703LedMode,
    battery_pct: Option<u8>,
    debug: bool,
) -> Result<(), String> {
    let resolved = mode.resolve_for_battery(battery_pct);
    let all = enumerate_hid();
    for &(pid, dev_idx) in &[
        (hidpp::PID_G703_WIRED, 0xFFu8),
        (hidpp::PID_G703_RECEIVER, 0x01u8),
    ] {
        let Some(short_dev) = all.iter().find(|d| {
            d.vid == hidpp::VID_LOGITECH
                && d.pid == pid
                && d.usage_page == hidpp::USAGE_PAGE_HIDPP
                && d.usage == 0x0001
        }) else {
            continue;
        };
        let Some(long_dev) = all.iter().find(|d| {
            d.vid == hidpp::VID_LOGITECH
                && d.pid == pid
                && d.usage_page == hidpp::USAGE_PAGE_HIDPP
                && d.usage == 0x0002
        }) else {
            continue;
        };
        let Ok(h_short) = open_rw(&short_dev.path, true) else {
            continue;
        };
        let Ok(h_long) = open_rw(&long_dev.path, true) else {
            continue;
        };

        let Some(resp) = hidpp_exchange(
            h_short.0,
            Some(h_long.0),
            hidpp::build_get_feature_index(dev_idx, hidpp::FEAT_RGB_EFFECTS),
            200,
        ) else {
            continue;
        };
        let Some(fidx) = hidpp::parse_feature_index(&resp) else {
            continue;
        };

        let onboard_idx = hidpp_exchange(
            h_short.0,
            Some(h_long.0),
            hidpp::build_get_feature_index(dev_idx, hidpp::FEAT_ONBOARD_PROFILES),
            160,
        )
        .and_then(|r| hidpp::parse_feature_index(&r));

        // Với chế độ Cycle: tắt SW control (0x8071 func 0x05 = 0) + chuyển 0x8100 về Onboard Mode (0x01)
        // + nạp lại profile hiện tại để chuột chạy hiệu ứng cầu vồng RGB phần cứng ngay lập tức.
        if resolved == G703LedMode::Cycle {
            let _ = hidpp_exchange(
                h_short.0,
                Some(h_long.0),
                hidpp::build_rgb_0x8071_sw_control(dev_idx, fidx, false),
                160,
            );
            let _ = hidpp_exchange(
                h_short.0,
                Some(h_long.0),
                hidpp::build_rgb_0x8071_power_state(dev_idx, fidx, false),
                160,
            );
            if let Some(ob_idx) = onboard_idx
                && hidpp_exchange(
                    h_short.0,
                    Some(h_long.0),
                    hidpp::build_onboard_set_mode(dev_idx, ob_idx, false),
                    160,
                )
                .is_some()
            {
                if let Some(cur) = hidpp_exchange(
                    h_short.0,
                    Some(h_long.0),
                    hidpp::build_short_request(dev_idx, ob_idx, 0x04, [0, 0, 0]),
                    160,
                ) && cur.len() >= 6
                {
                    let _ = hidpp_exchange(
                        h_short.0,
                        Some(h_long.0),
                        hidpp::build_short_request(dev_idx, ob_idx, 0x03, [cur[4], cur[5], 0]),
                        160,
                    );
                }
                return Ok(());
            }
        }

        // Với Tắt / Trắng / dải cầu vồng / Pin: bắt buộc bật CẢ HAI:
        // (1) 0x8100 -> Host Mode (0x02), và (2) 0x8071 func 0x05 -> [0x01, 0x03, 0x05] (SW control ON).
        if let Some(ob_idx) = onboard_idx {
            let _ = hidpp_exchange(
                h_short.0,
                Some(h_long.0),
                hidpp::build_onboard_set_mode(dev_idx, ob_idx, true),
                160,
            );
        }
        let _ = hidpp_exchange(
            h_short.0,
            Some(h_long.0),
            hidpp::build_rgb_0x8071_sw_control(dev_idx, fidx, true),
            160,
        );
        let _ = hidpp_exchange(
            h_short.0,
            Some(h_long.0),
            hidpp::build_rgb_0x8071_power_state(dev_idx, fidx, true),
            160,
        );
        let mut any_ok = false;
        for zone in [0u8, 1u8] {
            let pkt = hidpp::build_rgb_0x8071_set_zone(dev_idx, fidx, zone, resolved);
            let r = hidpp_exchange_long(h_long.0, h_short.0, pkt, 200);
            if debug {
                eprintln!("[hidpp-rgb pid={pid:04X}] zone={zone} mode={resolved:?} resp={r:02X?}");
            }
            if r.is_some() {
                any_ok = true;
            }
        }
        if any_ok {
            return Ok(());
        }
    }
    Err("không chỉnh được LED G703 (chuột đang ngủ hoặc chưa kết nối)".into())
}

fn send_monsgeek_feature(
    h: HANDLE,
    req: [u8; monsgeek::FEATURE_REPORT_LEN],
    wait_ms: u64,
) -> Result<[u8; monsgeek::FEATURE_REPORT_LEN], String> {
    // SAFETY: req có đúng 65 byte khớp FeatureReportByteLength.
    let ok_set = unsafe { HidD_SetFeature(h, req.as_ptr().cast(), req.len() as u32) };
    if !ok_set {
        return Err("HidD_SetFeature thất bại".into());
    }
    std::thread::sleep(std::time::Duration::from_millis(wait_ms));
    let mut resp = [0u8; monsgeek::FEATURE_REPORT_LEN];
    resp[0] = 0x00;
    // SAFETY: resp có đúng 65 byte khớp FeatureReportByteLength.
    let ok_get = unsafe { HidD_GetFeature(h, resp.as_mut_ptr().cast(), resp.len() as u32) };
    if !ok_get {
        return Err("HidD_GetFeature thất bại".into());
    }
    Ok(resp)
}

pub struct MonsgeekRaw {
    pub battery: [u8; 65],
    pub ping: [u8; 65],
}

pub fn query_monsgeek_raw(all: &[HidDeviceInfo]) -> Option<Result<MonsgeekRaw, String>> {
    let dev = all.iter().find(|d| {
        d.vid == monsgeek::VID_ROYUAN
            && d.pid == monsgeek::PID_M1W_DONGLE
            && d.usage_page == monsgeek::USAGE_PAGE_VENDOR
            && d.usage == monsgeek::USAGE_FEATURE
            && d.feature_len == monsgeek::FEATURE_REPORT_LEN as u16
    })?;

    let h = match open_rw(&dev.path, false) {
        Ok(h) => h,
        Err(e) => return Some(Err(e)),
    };
    let battery = match send_monsgeek_feature(h.0, monsgeek::build_battery_feature_request(), 25) {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    // Gửi 0x8F (GET_USB_VERSION) qua RF tới bàn phím để phân biệt đang bật với đã tắt/ngủ
    // (dongle 3151:4011 giữ cache % pin trong 0xF7 ngay cả khi đã gạt công tắc tắt bàn phím).
    let ping = match send_monsgeek_feature(h.0, monsgeek::build_ping_feature_request(), 60) {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    Some(Ok(MonsgeekRaw { battery, ping }))
}

pub fn poll_monsgeek_m1w(cached_pct: Option<u8>, debug: bool) -> Option<BatteryDevice> {
    let all = enumerate_hid();
    let raw = query_monsgeek_raw(&all)?;
    match raw {
        Ok(r) => {
            let alive = monsgeek::is_ping_alive(&r.ping);
            if debug {
                eprintln!(
                    "[monsgeek] 0xF7[0..12]={:02X?} 0x8F[0..8]={:02X?} alive={alive}",
                    &r.battery[..12],
                    &r.ping[..8]
                );
            }
            let parsed = monsgeek::parse_battery_feature_response(&r.battery).map(|mut b| {
                if !alive {
                    b.online = false;
                    b.charging = false;
                }
                b
            });
            Some(monsgeek::to_battery_device(parsed, cached_pct))
        }
        Err(e) => {
            if debug {
                eprintln!("[monsgeek] err: {e}");
            }
            Some(monsgeek::to_battery_device(None, cached_pct))
        }
    }
}

fn probe_g703_rgb(all: &[HidDeviceInfo]) -> String {
    let mut out = String::new();
    for &(pid, dev_idx) in &[
        (hidpp::PID_G703_WIRED, 0xFFu8),
        (hidpp::PID_G703_RECEIVER, 0x01u8),
    ] {
        let Some(short_dev) = all.iter().find(|d| {
            d.vid == hidpp::VID_LOGITECH
                && d.pid == pid
                && d.usage_page == hidpp::USAGE_PAGE_HIDPP
                && d.usage == 0x0001
        }) else {
            continue;
        };
        let long_dev = all.iter().find(|d| {
            d.vid == hidpp::VID_LOGITECH
                && d.pid == pid
                && d.usage_page == hidpp::USAGE_PAGE_HIDPP
                && d.usage == 0x0002
        });
        let Ok(h_short) = open_rw(&short_dev.path, true) else {
            continue;
        };
        let h_long = long_dev.and_then(|d| open_rw(&d.path, true).ok());
        let hl = h_long.as_ref().map(|h| h.0);

        for &(name, fid) in &[("0x8071 RGBEffects", 0x8071u16), ("0x8060 ReportRate", 0x8060u16)] {
            if let Some(resp) =
                hidpp_exchange(h_short.0, hl, hidpp::build_get_feature_index(dev_idx, fid), 200)
            {
                out.push_str(&format!("  [pid={pid:04X}] {name} idx: {resp:02X?}\n"));
                if let Some(fidx) = hidpp::parse_feature_index(&resp) {
                    if let Some(info) = hidpp_exchange(
                        h_short.0,
                        hl,
                        hidpp::build_short_request(dev_idx, fidx, 0x00, [0, 0, 0]),
                        200,
                    ) {
                        out.push_str(&format!("    func0 (info/count): {info:02X?}\n"));
                    }
                    if fid == 0x8071
                        && let Some(hl_h) = hl
                    {
                        for e in 0u8..6 {
                            if let Some(bytes) = hidpp_exchange(
                                h_short.0,
                                Some(hl_h),
                                hidpp::build_short_request(dev_idx, fidx, 0x00, [0, e, 0]),
                                120,
                            ) {
                                out.push_str(&format!(
                                    "    func0(z=0, e={e}): {:02X?}\n",
                                    &bytes[..bytes.len().min(16)]
                                ));
                            }
                        }
                        for f in [0x04u8, 0x05, 0x07, 0x08] {
                            let r = hidpp_exchange(
                                h_short.0,
                                Some(hl_h),
                                hidpp::build_short_request(dev_idx, fidx, f, [0, 0, 0]),
                                120,
                            );
                            if let Some(ref bytes) = r
                                && bytes.get(2) != Some(&0xFF)
                            {
                                out.push_str(&format!(
                                    "    func{f:X}(0): {:02X?}\n",
                                    &bytes[..bytes.len().min(12)]
                                ));
                            }
                        }
                    }
                }
            }
        }
        break;
    }
    out
}

pub fn probe_raw_hid() -> String {
    let all = enumerate_hid();
    let mut out = String::new();
    out.push_str("=== HID Devices (046D / 3151 / 4E45) ===\n");
    for d in &all {
        if matches!(d.vid, 0x046D | 0x3151 | 0x4E45) {
            out.push_str(&format!(
                "  VID={:04X} PID={:04X} UP=0x{:04X} U=0x{:04X} In={} Out={} Feat={} Prod='{}'\n",
                d.vid, d.pid, d.usage_page, d.usage, d.input_len, d.output_len, d.feature_len, d.product
            ));
        }
    }

    out.push_str("\n=== G703 Live Query ===\n");
    match poll_g703(&[800, 1600, 3200], None, true) {
        Some(g) => out.push_str(&format!("  {g:?}\n")),
        None => out.push_str("  (không tìm thấy G703)\n"),
    }
    out.push_str(&probe_g703_rgb(&all));

    out.push_str("\n=== MonsGeek M1W Live Query (3151:4011) ===\n");
    match query_monsgeek_raw(&all) {
        Some(Ok(r)) => {
            let alive = monsgeek::is_ping_alive(&r.ping);
            out.push_str(&format!("  0xF7[0..16]: {:02X?}\n", &r.battery[..16]));
            out.push_str(&format!(
                "  0x8F[0..16]: {:02X?} (alive={alive})\n",
                &r.ping[..16]
            ));
            let parsed = monsgeek::parse_battery_feature_response(&r.battery).map(|mut b| {
                if !alive {
                    b.online = false;
                    b.charging = false;
                }
                b
            });
            out.push_str(&format!(
                "  device: {:?}\n",
                monsgeek::to_battery_device(parsed, None)
            ));
        }
        Some(Err(e)) => out.push_str(&format!("  error: {e}\n")),
        None => out.push_str("  (không tìm thấy dongle 3151:4011)\n"),
    }

    let _ = null_mut::<u8>();
    out
}
