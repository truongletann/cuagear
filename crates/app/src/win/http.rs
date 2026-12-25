use std::ffi::c_void;

use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_REDIRECTS,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

use super::wide;

const MAX_BODY: usize = 8 * 1024 * 1024;

pub struct Response {
    pub status: u32,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void, what: &str) -> Result<Self, String> {
        if h.is_null() {
            Err(format!("WinHTTP: {what} thất bại"))
        } else {
            Ok(Self(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Handle WinHTTP hợp lệ, đóng đúng một lần.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

pub fn get(host: &str, path: &str, follow: bool) -> Result<Response, String> {
    let agent = wide(concat!("cuagear/", env!("CARGO_PKG_VERSION")));
    let host_w = wide(host);
    let path_w = wide(path);
    let verb = wide("GET");

    // SAFETY: Chuỗi wide sống hết hàm; handle được quản lý bằng RAII `Handle`.
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "mở phiên",
        )?;
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let conn = Handle::new(
            WinHttpConnect(
                session.0,
                PCWSTR(host_w.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ),
            "kết nối",
        )?;
        let req = Handle::new(
            WinHttpOpenRequest(
                conn.0,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "tạo yêu cầu",
        )?;

        if !follow {
            let opt = WINHTTP_DISABLE_REDIRECTS.to_le_bytes();
            let _ = WinHttpSetOption(
                Some(req.0 as *const c_void),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&opt),
            );
        }

        WinHttpSendRequest(req.0, None, None, 0, 0, 0)
            .map_err(|e| format!("WinHTTP gửi yêu cầu lỗi: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("WinHTTP nhận phản hồi lỗi: {e}"))?;

        let mut status = 0u32;
        let mut slen = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut slen,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("WinHTTP đọc status lỗi: {e}"))?;

        let mut loc_buf = [0u16; 1024];
        let mut llen = (loc_buf.len() * 2) as u32;
        let location = WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(loc_buf.as_mut_ptr().cast()),
            &mut llen,
            std::ptr::null_mut(),
        )
        .ok()
        .map(|()| String::from_utf16_lossy(&loc_buf[..(llen as usize) / 2]));

        let mut body = Vec::new();
        if follow {
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req.0, &mut avail)
                    .map_err(|e| format!("WinHTTP kiểm tra dữ liệu lỗi: {e}"))?;
                if avail == 0 {
                    break;
                }
                if body.len() + avail as usize > MAX_BODY {
                    return Err("phản hồi tải về vượt quá giới hạn 8MB".into());
                }
                let start = body.len();
                body.resize(start + avail as usize, 0);
                let mut got = 0u32;
                WinHttpReadData(req.0, body[start..].as_mut_ptr().cast(), avail, &mut got)
                    .map_err(|e| format!("WinHTTP đọc dữ liệu lỗi: {e}"))?;
                body.truncate(start + got as usize);
                if got == 0 {
                    break;
                }
            }
        }

        Ok(Response {
            status,
            location,
            body,
        })
    }
}
