pub mod audio;
pub mod bluetooth;
pub mod hid;
pub mod http;
pub mod osd;
pub mod popup;
pub mod probe;
pub mod setup;
pub mod tray;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct ComGuard(bool);

impl ComGuard {
    pub fn sta() -> Self {
        // SAFETY: Khởi tạo COM STA trên luồng hiện tại; CoUninitialize chỉ gọi nếu thành công.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }

    pub fn mta() -> Self {
        // SAFETY: Khởi tạo COM MTA trên luồng worker; CoUninitialize chỉ gọi nếu thành công.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Khớp 1-1 với CoInitializeEx thành công ở cùng luồng.
            unsafe { CoUninitialize() };
        }
    }
}

pub fn is_dark_mode() -> bool {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut size = size_of::<u32>() as u32;
    let mut kind = REG_DWORD;
    // SAFETY: Các chuỗi wide kết thúc bằng 0 và bộ đệm u32 hợp lệ.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            Some(&mut kind),
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        data == 0
    } else {
        true
    }
}

pub struct SingleInstance(HANDLE);

impl SingleInstance {
    pub fn acquire() -> Result<Option<Self>, String> {
        let name = wide(r"Local\cuagear_single_instance");
        // SAFETY: Tên mutex kết thúc bằng 0; handle đóng trong Drop.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
            .map_err(|e| format!("CreateMutexW lỗi: {e}"))?;
        // SAFETY: Đọc lỗi gần nhất ngay sau CreateMutexW.
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already {
            // SAFETY: Đóng handle trước khi trả về None.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Ok(None);
        }
        Ok(Some(Self(handle)))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: Handle hợp lệ do CreateMutexW tạo ra.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
