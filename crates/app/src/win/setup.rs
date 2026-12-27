use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use cuagear_core::config::default_config_template;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::PCWSTR;

use crate::install::{TASK_NAME, path_with, path_without, task_xml};
use crate::state::{config_dir, config_path};
use crate::update::{REPO, has_configured_key, is_newer, tag_from_location, verify};

use super::{http, wide};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate(String),
    Available(String),
    Updated(String),
}

impl UpdateOutcome {
    pub fn summary(&self) -> String {
        match self {
            Self::UpToDate(tag) => format!("cuagear đang là bản mới nhất ({tag})."),
            Self::Available(tag) => format!("Có bản mới {tag} trên GitHub Releases."),
            Self::Updated(tag) => format!("Đã cập nhật cuagear lên {tag} và đang khởi động lại."),
        }
    }
}

fn install_dir() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Programs").join("cuagear"))
        .ok_or_else(|| "thiếu biến môi trường LOCALAPPDATA".into())
}

fn run_hidden(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("không chạy được {program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = if err.trim().is_empty() {
            stdout.trim()
        } else {
            err.trim()
        };
        Err(format!("{program} lỗi: {msg}"))
    }
}

fn stop_other_instances() {
    let pid = std::process::id();
    if run_hidden(
        "taskkill",
        &["/F", "/IM", "cuagear.exe", "/FI", &format!("PID ne {pid}")],
    )
    .is_ok()
    {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

fn update_user_path(dir: &str, add: bool) -> Result<(), String> {
    let env_key = wide("Environment");
    let path_name = wide("Path");
    // SAFETY: Mở HKCU\Environment đọc/ghi Path của người dùng hiện tại và đóng key trước khi thoát.
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(env_key.as_ptr()),
            Some(0),
            KEY_READ | KEY_WRITE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("không mở được HKCU\\Environment: {e}"))?;

        let mut kind = REG_VALUE_TYPE(0);
        let mut len = 0u32;
        let q1 = RegQueryValueExW(
            hkey,
            PCWSTR(path_name.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut len),
        );

        let current = if q1 == ERROR_FILE_NOT_FOUND {
            String::new()
        } else if q1.is_err() {
            let _ = RegCloseKey(hkey);
            return Err(format!("không đọc được kích thước User PATH: {q1:?}"));
        } else if len == 0 {
            String::new()
        } else {
            let mut buf = vec![0u16; (len as usize).div_ceil(2)];
            let q2 = RegQueryValueExW(
                hkey,
                PCWSTR(path_name.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            );
            if q2.is_err() {
                let _ = RegCloseKey(hkey);
                return Err(format!("không đọc được User PATH: {q2:?}"));
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        };

        let updated = if add {
            path_with(&current, dir)
        } else {
            path_without(&current, dir)
        };
        if let Some(new_path) = updated {
            let w = wide(&new_path);
            let bytes = std::slice::from_raw_parts(w.as_ptr().cast::<u8>(), w.len() * 2);
            let _ = RegSetValueExW(
                hkey,
                PCWSTR(path_name.as_ptr()),
                Some(0),
                REG_EXPAND_SZ,
                Some(bytes),
            );
            let env_w = wide("Environment");
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(env_w.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                1000,
                None,
            );
        }
        let _ = RegCloseKey(hkey);
    }
    Ok(())
}

fn current_user_id() -> String {
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let user = std::env::var("USERNAME").unwrap_or_default();
    if domain.is_empty() {
        user
    } else {
        format!("{domain}\\{user}")
    }
}

pub fn is_autostart_enabled() -> bool {
    run_hidden("schtasks", &["/Query", "/TN", TASK_NAME]).is_ok()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        register_task(&exe.to_string_lossy())
    } else {
        let _ = run_hidden("schtasks", &["/Delete", "/F", "/TN", TASK_NAME]);
        Ok(())
    }
}

fn register_task(exe_path: &str) -> Result<(), String> {
    let xml = task_xml(exe_path, &current_user_id());
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    let xml_path = std::env::temp_dir().join("cuagear-task.xml");
    std::fs::write(&xml_path, bytes).map_err(|e| format!("ghi XML task lỗi: {e}"))?;
    let res = run_hidden(
        "schtasks",
        &[
            "/Create",
            "/F",
            "/TN",
            TASK_NAME,
            "/XML",
            &xml_path.to_string_lossy(),
        ],
    );
    let _ = std::fs::remove_file(&xml_path);
    res
}

pub fn run_install() -> Result<(), String> {
    let src = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir()?;
    let dst = dir.join("cuagear.exe");

    stop_other_instances();
    std::fs::create_dir_all(&dir).map_err(|e| format!("tạo thư mục cài lỗi: {e}"))?;
    if !src
        .to_string_lossy()
        .eq_ignore_ascii_case(&dst.to_string_lossy())
    {
        std::fs::copy(&src, &dst).map_err(|e| format!("sao chép cuagear.exe lỗi: {e}"))?;
    }
    update_user_path(&dir.to_string_lossy(), true)?;
    register_task(&dst.to_string_lossy())?;

    if run_hidden("schtasks", &["/Run", "/TN", TASK_NAME]).is_err() {
        let _ = Command::new(&dst)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
            .spawn();
    }
    println!("Đã cài cuagear vào {}", dst.display());
    Ok(())
}

pub fn run_uninstall(all: bool) -> Result<(), String> {
    let dir = install_dir()?;
    stop_other_instances();
    let _ = run_hidden("schtasks", &["/Delete", "/F", "/TN", TASK_NAME]);
    let _ = update_user_path(&dir.to_string_lossy(), false);

    if all
        && let Some(cfg) = config_dir()
    {
        let _ = std::fs::remove_dir_all(&cfg);
    }

    let dir_s = dir.to_string_lossy().replace('"', "");
    let script = format!("ping 127.0.0.1 -n 2 > nul & rmdir /S /Q \"{dir_s}\"");
    let _ = Command::new("cmd")
        .args(["/C", &script])
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn();

    if all {
        println!("Đã gỡ cuagear và xóa toàn bộ cấu hình.");
    } else {
        println!("Đã gỡ cuagear (giữ lại %APPDATA%\\cuagear\\config.toml).");
    }
    Ok(())
}

pub fn run_update(check_only: bool) -> Result<UpdateOutcome, String> {
    let path = format!("/{REPO}/releases/latest");
    let resp = http::get("github.com", &path, false)?;
    let Some(loc) = resp.location.as_deref() else {
        return Err(format!(
            "không tìm thấy bản phát hành mới (HTTP {})",
            resp.status
        ));
    };
    let Some(tag) = tag_from_location(loc) else {
        return Err(format!("không đọc được phiên bản từ {loc}"));
    };
    let cur = env!("CARGO_PKG_VERSION");
    if !is_newer(tag, cur) {
        return Ok(UpdateOutcome::UpToDate(tag.to_string()));
    }
    if check_only {
        return Ok(UpdateOutcome::Available(tag.to_string()));
    }
    if !has_configured_key() {
        return Err("chưa cấu hình khóa công khai Ed25519 — từ chối tự thay binary chưa ký".into());
    }

    let bin_path = format!("/{REPO}/releases/download/{tag}/cuagear.exe");
    let sig_path = format!("/{REPO}/releases/download/{tag}/cuagear.exe.sig");
    let bin = http::get("github.com", &bin_path, true)?;
    let sig = http::get("github.com", &sig_path, true)?;
    if bin.status != 200 || sig.status != 200 {
        return Err(format!(
            "tải bản cập nhật thất bại (exe={}, sig={})",
            bin.status, sig.status
        ));
    }
    if !verify(&bin.body, &sig.body) {
        return Err("chữ ký Ed25519 không hợp lệ — hủy cập nhật!".into());
    }

    let cur_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let old_exe = cur_exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old_exe);
    std::fs::rename(&cur_exe, &old_exe).map_err(|e| format!("đổi tên binary cũ lỗi: {e}"))?;
    if let Err(e) = std::fs::write(&cur_exe, &bin.body) {
        let _ = std::fs::rename(&old_exe, &cur_exe);
        return Err(format!("ghi bản mới lỗi: {e}"));
    }

    // Trì hoãn khởi chạy bản mới ~1s để tiến trình cũ kịp thoát và nhả SingleInstance Mutex.
    let exe_s = cur_exe.to_string_lossy().replace('"', "");
    let script = format!("ping 127.0.0.1 -n 2 > nul & start \"\" \"{exe_s}\"");
    let _ = Command::new("cmd")
        .args(["/C", &script])
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn();
    Ok(UpdateOutcome::Updated(tag.to_string()))
}

/// Dọn file `cuagear.exe.old` còn sót lại sau lần tự cập nhật trước.
pub fn cleanup_old_exe() {
    if let Ok(cur_exe) = std::env::current_exe() {
        let old_exe = cur_exe.with_extension("exe.old");
        let _ = std::fs::remove_file(old_exe);
    }
}

pub fn open_or_create_config() -> Result<(), String> {
    let dir = config_dir().ok_or_else(|| "thiếu APPDATA".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = config_path().ok_or_else(|| "thiếu đường dẫn config".to_string())?;
    if !path.exists() {
        std::fs::write(&path, default_config_template()).map_err(|e| e.to_string())?;
    }
    let verb = wide("open");
    let file = wide(&path.to_string_lossy());
    // SAFETY: Mở config.toml bằng trình soạn thảo mặc định của Windows.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_outcome_formats_messages() {
        assert!(
            UpdateOutcome::UpToDate("v0.1.0".into())
                .summary()
                .contains("v0.1.0")
        );
        assert!(
            UpdateOutcome::Available("v0.2.0".into())
                .summary()
                .contains("v0.2.0")
        );
        assert!(
            UpdateOutcome::Updated("v0.2.0".into())
                .summary()
                .contains("v0.2.0")
        );
    }
}
