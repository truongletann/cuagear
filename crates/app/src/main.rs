#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod install;
mod state;
mod update;
mod win;

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use cli::Command;
use state::{
    AppController, WM_APP_ALERT, WM_APP_REFRESH, WM_APP_SHOW_POPUP, WM_APP_UPDATE_DONE, WorkerCmd,
};
use win::osd::{CapsOsd, handle_raw_input_capslock, register_capslock_raw_input};
use win::popup::PopupWindow;
use win::setup::UpdateOutcome;
use win::tray::{
    IDM_AUTOSTART, IDM_EXIT, IDM_HFP_GUARD, IDM_OPEN_CONFIG, IDM_PIN_AUTO, IDM_PIN_DEV_BASE,
    IDM_REFRESH, IDM_UPDATE, TrayIcon, WM_TRAY_ICON, show_context_menu_for,
};
use win::{ComGuard, SingleInstance, setup, wide};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVNODES_CHANGED, DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W,
    DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, KillTimer, MSG, MSGFLT_ALLOW,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterDeviceNotificationW, RegisterWindowMessageW, SetTimer, SetWindowLongPtrW,
    TranslateMessage, UnregisterDeviceNotification, WM_CLOSE, WM_COMMAND, WM_DEVICECHANGE,
    WM_ENDSESSION, WM_INPUT, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows::core::PCWSTR;

const MAIN_CLASS: &str = "CuagearMainHostWnd";
const TRAY_RETRY_TIMER_ID: usize = 1;
const TRAY_RETRY_MS: u32 = 1500;

fn log_event(msg: &str) {
    let Some(dir) = state::config_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("cuagear.log");
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() > 32 * 1024
    {
        let _ = std::fs::write(&path, "");
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let pid = std::process::id();
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(f, "[{secs}] pid={pid} {msg}");
    }
}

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
            match setup::run_update(check) {
                Ok(out) => println!("{}", out.summary()),
                Err(e) => {
                    eprintln!("Cập nhật lỗi: {e}");
                    std::process::exit(1);
                }
            }
        }
        Command::Run { debug } => {
            if debug {
                attach_parent_console_if_cli();
            }
            std::panic::set_hook(Box::new(|info| {
                log_event(&format!("PANIC: {info}"));
            }));
            if let Err(e) = run_tray_app(debug) {
                log_event(&format!("run_tray_app error: {e}"));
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
    update_result: Arc<Mutex<Option<Result<UpdateOutcome, String>>>>,
    taskbar_created_msg: u32,
    debug: bool,
}

fn run_tray_app(debug: bool) -> Result<(), String> {
    let _single = match SingleInstance::acquire()? {
        Some(g) => g,
        None => {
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

    setup::cleanup_old_exe();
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
    let tb_name = wide("TaskbarCreated");
    // SAFETY: Đăng ký thông điệp chuẩn của Explorer và mở lọc UIPI (phòng khi chạy quyền cao hơn Explorer).
    let taskbar_created_msg = unsafe {
        let m = RegisterWindowMessageW(PCWSTR(tb_name.as_ptr()));
        if m != 0 {
            let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
        }
        m
    };
    if !tray.is_registered() {
        log_event("tray NIM_ADD deferred at startup -> arming retry timer");
        // SAFETY: Hẹn thử lại gắn icon mỗi 1.5s cho tới khi Explorer dựng xong taskbar.
        unsafe {
            SetTimer(Some(hwnd), TRAY_RETRY_TIMER_ID, TRAY_RETRY_MS, None);
        }
    }
    log_event(&format!("started v{} (debug={debug})", env!("CARGO_PKG_VERSION")));

    let host = Box::new(RefCell::new(HostState {
        controller: Arc::clone(&controller),
        tray,
        popup,
        osd,
        update_result: Arc::new(Mutex::new(None)),
        taskbar_created_msg,
        debug,
    }));

    let mut filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        // SAFETY: Lấy GUID chuẩn của lớp HID.
        dbcc_classguid: unsafe { HidD_GetHidGuid() },
        ..Default::default()
    };
    // SAFETY: Lưu *const RefCell<HostState> vào GWLP_USERDATA để tránh aliasing UB khi re-enter.
    let dev_notify = unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, std::ptr::from_ref(&*host) as isize);
        register_capslock_raw_input(hwnd);
        RegisterDeviceNotificationW(
            windows::Win32::Foundation::HANDLE(hwnd.0),
            std::ptr::from_mut(&mut filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok()
    };

    let mut msg = MSG::default();
    // SAFETY: Vòng lặp GetMessageW chuẩn của luồng UI.
    unsafe {
        loop {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret <= 0 {
                log_event(&format!(
                    "message loop exit: ret={ret} msg=0x{:04X} wparam={} lparam={}",
                    msg.message, msg.wParam.0, msg.lParam.0
                ));
                break;
            }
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
    // SAFETY: Con trỏ RefCell<HostState> sống hết vòng lặp GetMessageW và xóa trước DestroyWindow.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<HostState>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let cell = unsafe { &*ptr };

    match msg {
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                if let Ok(mut host) = cell.try_borrow_mut() {
                    let anchor = host.tray.anchor_rect();
                    host.popup.toggle(anchor);
                }
            } else if event == WM_RBUTTONUP {
                // Nhả borrow trước TrackPopupMenuEx (modal loop có thể re-enter host_wnd_proc!).
                let menu_state = cell.try_borrow_mut().ok().map(|mut host| {
                    host.popup.hide();
                    let snap = host.controller.snapshot();
                    (
                        snap.config.hfp_guard,
                        setup::is_autostart_enabled(),
                        snap.devices,
                        snap.config.tray_device,
                    )
                });
                if let Some((hfp_guard, autostart, devices, pinned)) = menu_state {
                    show_context_menu_for(
                        hwnd,
                        hfp_guard,
                        autostart,
                        &devices,
                        pinned.as_deref(),
                    );
                }
            }
            LRESULT(0)
        }
        WM_APP_REFRESH => {
            if let Ok(mut host) = cell.try_borrow_mut() {
                let snap = host.controller.snapshot();
                host.tray.update(&snap.tray);
                host.popup.refresh();
            }
            LRESULT(0)
        }
        WM_APP_ALERT => {
            if let Ok(host) = cell.try_borrow() {
                for ev in host.controller.take_alerts() {
                    host.tray.show_alert(&ev);
                }
            }
            LRESULT(0)
        }
        WM_APP_SHOW_POPUP => {
            if let Ok(mut host) = cell.try_borrow_mut() {
                let anchor = host.tray.anchor_rect();
                host.popup.show(anchor);
            }
            LRESULT(0)
        }
        WM_APP_UPDATE_DONE => {
            let res = cell
                .try_borrow()
                .ok()
                .and_then(|host| host.update_result.lock().ok().and_then(|mut g| g.take()));
            if let Some(outcome) = res {
                let mut should_quit = false;
                if let Ok(host) = cell.try_borrow() {
                    match &outcome {
                        Ok(out) => {
                            host.tray
                                .show_info("Cập nhật — cuagear", &out.summary(), false);
                            should_quit = matches!(out, UpdateOutcome::Updated(_));
                        }
                        Err(e) => {
                            host.tray.show_info("Cập nhật lỗi — cuagear", e, true);
                        }
                    }
                }
                if should_quit {
                    log_event("PostQuitMessage(0) after update");
                    // SAFETY: Thoát tiến trình cũ để nhả Mutex cho bản cập nhật mới khởi chạy.
                    unsafe { PostQuitMessage(0) };
                }
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            let ev = wparam.0 as u32;
            if matches!(
                ev,
                DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE | DBT_DEVNODES_CHANGED
            ) && let Ok(host) = cell.try_borrow()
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
                && let Ok(host) = cell.try_borrow()
                && host.controller.snapshot().config.osd_capslock
            {
                host.osd.show(caps_on);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                IDM_REFRESH => {
                    if let Ok(host) = cell.try_borrow() {
                        host.controller.send(WorkerCmd::RefreshNow);
                    }
                }
                IDM_HFP_GUARD => {
                    if let Ok(host) = cell.try_borrow() {
                        host.controller.send(WorkerCmd::ToggleHfpGuard);
                    }
                }
                IDM_OPEN_CONFIG => {
                    let _ = setup::open_or_create_config();
                }
                IDM_AUTOSTART => {
                    let next = !setup::is_autostart_enabled();
                    let _ = setup::set_autostart(next);
                }
                IDM_UPDATE => {
                    if let Ok(host) = cell.try_borrow() {
                        let slot = Arc::clone(&host.update_result);
                        let hwnd_raw = hwnd.0 as isize;
                        std::thread::spawn(move || {
                            let res = setup::run_update(false);
                            if let Ok(mut g) = slot.lock() {
                                *g = Some(res);
                            }
                            // SAFETY: Thông báo luồng UI hiển thị kết quả cập nhật.
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as *mut _)),
                                    WM_APP_UPDATE_DONE,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        });
                    }
                }
                IDM_PIN_AUTO => {
                    if let Ok(host) = cell.try_borrow() {
                        host.controller.send(WorkerCmd::SetTrayDevice(None));
                    }
                }
                id if (IDM_PIN_DEV_BASE..IDM_PIN_DEV_BASE + 16).contains(&id) => {
                    let idx = id - IDM_PIN_DEV_BASE;
                    if let Ok(host) = cell.try_borrow() {
                        let snap = host.controller.snapshot();
                        if let Some(dev) = snap
                            .devices
                            .iter()
                            .filter(|d| d.power != cuagear_core::model::PowerState::Disconnected)
                            .nth(idx)
                        {
                            host.controller
                                .send(WorkerCmd::SetTrayDevice(Some(dev.id.clone())));
                        }
                    }
                }
                IDM_EXIT => {
                    log_event("PostQuitMessage(0) via IDM_EXIT");
                    // SAFETY: Kết thúc vòng lặp thông điệp sạch sẽ.
                    unsafe { PostQuitMessage(0) };
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TRAY_RETRY_TIMER_ID
                && let Ok(mut host) = cell.try_borrow_mut()
            {
                let done = if host.tray.is_registered() {
                    true
                } else {
                    let snap = host.controller.snapshot();
                    host.tray.recreate(&snap.tray)
                };
                if done {
                    // SAFETY: Đã gắn được tray icon nên hủy timer retry.
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TRAY_RETRY_TIMER_ID);
                    }
                    log_event("tray icon registered on retry");
                }
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let ev = wparam.0 as u32;
            if matches!(ev, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND)
                && let Ok(host) = cell.try_borrow()
            {
                if host.debug {
                    eprintln!("[power] WM_POWERBROADCAST (0x{ev:04X}) -> RefreshNow");
                }
                host.controller.send(WorkerCmd::RefreshNow);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            log_event("ignored WM_CLOSE on hidden host window");
            LRESULT(0)
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                log_event("PostQuitMessage(0) via WM_ENDSESSION");
                // SAFETY: Windows đang đăng xuất / tắt máy -> thoát sạch sẽ.
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        other => {
            if let Ok(mut host) = cell.try_borrow_mut()
                && host.taskbar_created_msg != 0
                && other == host.taskbar_created_msg
            {
                log_event("TaskbarCreated received -> recreating tray icon");
                let snap = host.controller.snapshot();
                if host.tray.recreate(&snap.tray) {
                    // SAFETY: Đã gắn được tray icon nên hủy timer retry nếu còn.
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TRAY_RETRY_TIMER_ID);
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}
