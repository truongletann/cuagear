#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod install;
mod state;
mod update;
mod win;

use std::sync::Arc;

use cli::Command;
use state::{AppController, WM_APP_ALERT, WM_APP_REFRESH, WM_APP_SHOW_POPUP, WorkerCmd};
use win::osd::{CapsOsd, handle_raw_input_capslock, register_capslock_raw_input};
use win::popup::PopupWindow;
use win::tray::{
    IDM_AUTOSTART, IDM_EXIT, IDM_HFP_GUARD, IDM_OPEN_CONFIG, IDM_REFRESH, IDM_UPDATE, TrayIcon,
    WM_TRAY_ICON,
};
use win::{ComGuard, SingleInstance, setup, wide};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVNODES_CHANGED,
    DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W, DEVICE_NOTIFY_WINDOW_HANDLE,
    DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterDeviceNotificationW, SetWindowLongPtrW, TranslateMessage, UnregisterDeviceNotification,
    WM_COMMAND, WM_DEVICECHANGE, WM_INPUT, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::PCWSTR;

const MAIN_CLASS: &str = "CuagearMainHostWnd";

fn attach_parent_console_if_cli() {
    // SAFETY: Khi release build dùng windows_subsystem = "windows", gắn lại console cha cho lệnh CLI.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    let cmd = match cli::parse() {
        Ok(c) => c,
        Err(e) => {
            attach_parent_console_if_cli();
            eprintln!("Lỗi: {e}");
            std::process::exit(2);
        }
    };

    match cmd {
        Command::Help => {
            attach_parent_console_if_cli();
            print!("{}", cli::help_text());
        }
        Command::Version => {
            attach_parent_console_if_cli();
            println!("cuagear {}", env!("CARGO_PKG_VERSION"));
        }
        Command::Probe => {
            attach_parent_console_if_cli();
            if let Err(e) = win::probe::run_probe() {
                eprintln!("Probe lỗi: {e}");
                std::process::exit(1);
            }
        }
        Command::Install => {
            attach_parent_console_if_cli();
            if let Err(e) = setup::run_install() {
                eprintln!("Cài đặt lỗi: {e}");
                std::process::exit(1);
            }
        }
        Command::Uninstall { all } => {
            attach_parent_console_if_cli();
            if let Err(e) = setup::run_uninstall(all) {
                eprintln!("Gỡ cài đặt lỗi: {e}");
                std::process::exit(1);
            }
        }
        Command::Update { check } => {
            attach_parent_console_if_cli();
            if let Err(e) = setup::run_update(check) {
                eprintln!("Cập nhật lỗi: {e}");
                std::process::exit(1);
            }
        }
        Command::Run { debug } => {
            if debug {
                attach_parent_console_if_cli();
            }
            if let Err(e) = run_tray_app(debug) {
                if debug {
                    eprintln!("cuagear lỗi: {e}");
                }
                std::process::exit(1);
            }
        }
    }
}

struct HostState {
    controller: Arc<AppController>,
    tray: TrayIcon,
    popup: PopupWindow,
    osd: CapsOsd,
    debug: bool,
}

fn run_tray_app(debug: bool) -> Result<(), String> {
    let _single = match SingleInstance::acquire()? {
        Some(g) => g,
        None => {
            // Đã có instance đang chạy — đánh thức mở popup rồi thoát gọn.
            let cls = wide(MAIN_CLASS);
            // SAFETY: Tìm cửa sổ ẩn của instance hiện tại và gửi WM_APP_SHOW_POPUP.
            unsafe {
                if let Ok(existing) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
                    let _ = PostMessageW(Some(existing), WM_APP_SHOW_POPUP, WPARAM(0), LPARAM(0));
                }
            }
            return Ok(());
        }
    };

    let _com = ComGuard::sta();
    let cls = wide(MAIN_CLASS);
    // SAFETY: Đăng ký và tạo cửa sổ host ẩn nhận thông điệp tray, hotplug và raw input.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW lỗi: {e}"))?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR::null(),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW(host) lỗi: {e}"))?
    };

    let controller = AppController::start(hwnd, debug);
    let initial = controller.snapshot();
    let tray = TrayIcon::create(hwnd, &initial.tray)?;
    let popup = PopupWindow::create(Arc::clone(&controller))?;
    let osd = CapsOsd::create()?;

    let mut host = Box::new(HostState {
        controller: Arc::clone(&controller),
        tray,
        popup,
        osd,
        debug,
    });

    // Đăng ký WM_DEVICECHANGE cho HID hotplug & WM_INPUT cho CapsLock OSD
    let mut filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        // SAFETY: Lấy GUID chuẩn của lớp HID.
        dbcc_classguid: unsafe { HidD_GetHidGuid() },
        ..Default::default()
    };
    // SAFETY: Gán GWLP_USERDATA, đăng ký device notification & Raw Input trên host hwnd.
    let dev_notify = unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *host as *mut HostState) as isize);
        register_capslock_raw_input(hwnd);
        RegisterDeviceNotificationW(
            windows::Win32::Foundation::HANDLE(hwnd.0),
            std::ptr::from_mut(&mut filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok()
    };

    // Vòng lặp thông điệp Win32 chính
    let mut msg = MSG::default();
    // SAFETY: Vòng lặp GetMessageW chuẩn của luồng UI.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        if let Some(hdev) = dev_notify {
            let _ = UnregisterDeviceNotification(hdev);
        }
        let _ = DestroyWindow(hwnd);
    }

    controller.send(WorkerCmd::Shutdown);
    drop(host);
    Ok(())
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Con trỏ HostState sống hết vòng lặp GetMessageW và được xóa trước DestroyWindow.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut HostState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let host = unsafe { &mut *ptr };

    match msg {
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                let anchor = host.tray.anchor_rect();
                host.popup.toggle(anchor);
            } else if event == WM_RBUTTONUP {
                host.popup.hide();
                let snap = host.controller.snapshot();
                host.tray
                    .show_context_menu(snap.config.hfp_guard, setup::is_autostart_enabled());
            }
            LRESULT(0)
        }
        WM_APP_REFRESH => {
            let snap = host.controller.snapshot();
            host.tray.update(&snap.tray);
            host.popup.refresh();
            LRESULT(0)
        }
        WM_APP_ALERT => {
            for ev in host.controller.take_alerts() {
                host.tray.show_alert(&ev);
            }
            LRESULT(0)
        }
        WM_APP_SHOW_POPUP => {
            let anchor = host.tray.anchor_rect();
            host.popup.show(anchor);
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            let ev = wparam.0 as u32;
            if ev == DBT_DEVICEARRIVAL
                || ev == DBT_DEVICEREMOVECOMPLETE
                || ev == DBT_DEVNODES_CHANGED
            {
                if host.debug {
                    eprintln!("[hotplug] WM_DEVICECHANGE (0x{ev:04X}) -> RefreshNow");
                }
                host.controller.send(WorkerCmd::RefreshNow);
            }
            LRESULT(0)
        }
        WM_INPUT => {
            if let Some(caps_on) = handle_raw_input_capslock(lparam)
                && host.controller.snapshot().config.osd_capslock
            {
                host.osd.show(caps_on);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                IDM_REFRESH => host.controller.send(WorkerCmd::RefreshNow),
                IDM_HFP_GUARD => host.controller.send(WorkerCmd::ToggleHfpGuard),
                IDM_OPEN_CONFIG => {
                    let _ = setup::open_or_create_config();
                }
                IDM_AUTOSTART => {
                    let next = !setup::is_autostart_enabled();
                    let _ = setup::set_autostart(next);
                }
                IDM_UPDATE => {
                    std::thread::spawn(|| {
                        let _ = setup::run_update(false);
                    });
                }
                IDM_EXIT => {
                    // SAFETY: Kết thúc vòng lặp thông điệp sạch sẽ.
                    unsafe { PostQuitMessage(0) };
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
