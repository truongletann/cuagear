# Design — `cuagear` v1.0

> Tiện ích khay hệ thống (system tray) thuần Rust, một file `.exe` gọn nhẹ cho Windows 10/11: theo dõi pin & trạng thái sạc ngoại vi, bật/tắt Bluetooth, chuyển nhanh audio & chặn Hands-Free bị rè, đổi DPI chuột và OSD CapsLock.

## 1. Mục đích & Bối cảnh (`for me`)

`cuagear` thuộc hệ tiện ích cá nhân `cua*` (cùng triết lý với `cuago`: Rust thuần, 1 file `.exe` duy nhất, không kéo runtime nặng, chạy nền 24/7 trên Windows tray).

Thay vì phải cài và để chạy nền cùng lúc Logitech G HUB, MonsGeek Cloud Driver, và mở đi mở lại Windows Settings để bật Bluetooth, đổi loa/mic hay xử lý lỗi tai nghe Bluetooth nhảy sang Hands-Free bị rè tiếng, `cuagear` gom toàn bộ thao tác dùng hàng ngày vào một popup gọn nhẹ bật lên từ khay hệ thống.

### Phần cứng mục tiêu (đã quét xác thực trực tiếp trên máy)

| Thiết bị | Kết nối & ID thực tế | Kênh đọc/điều khiển (v1) | Ghi chú |
|---|---|---|---|
| **Logitech G703 LIGHTSPEED HERO** | Dongle 2.4GHz `046D:C539` & cáp USB `046D:C090` | HID++ 2.0 trên `UP=0xFF00` (`U=0x0001` 7B short, `U=0x0002` 20B long) | Có thể hiện diện cả hai cùng lúc khi đang cắm sạc → gộp thành 1 thiết bị logic duy nhất (ưu tiên bản cắm dây). Đọc `%` pin, trạng thái sạc/đầy/sleep, xem & đổi DPI. |
| **MonsGeek M1W** (ROYUAN) | Dongle 2.4GHz `3151:4011` | Vendor HID `UP=0xFFFF U=0x0002` (`mi_02`, Feature Report 65B) + `U=0x0001` (`mi_01&col05`, Input 4B) | Đọc `%` pin, trạng thái sạc & sleep qua gói HID riêng của Royuan/MonsGeek. |
| **NEO Studio NEO75** | USB cắm dây `4E45:4E75` (QMK/VIA `UP=0xFF60 U=0x0061`) | Không có pin | Không hiện trong danh sách pin; là động lực chính cho OSD CapsLock (OSD Layer dời sang v1.1). |
| **Bluetooth & Audio chuẩn** | `Intel(R) Wireless Bluetooth(R)`, `Speakers (2- SMSL USB DAC)`, `Microphone (LCS USB Audio)`, các cổng màn hình (LG/HP/Sculptor), thiết bị BT audio đã ghép đôi | WinRT `Radio` + Windows Bluetooth APIs + `CfgMgr32` (`DEVPKEY_Bluetooth_Battery`) + Core Audio COM (`IMMDeviceEnumerator`, `IMMNotificationClient`, `IPolicyConfig`) | Bật/tắt Bluetooth, kết nối/ngắt thiết bị BT đã ghép đôi, chuyển nhanh Loa ↔ Tai nghe, giữ Mic rời (`LCS USB Audio`), chặn Hands-Free AG Audio (`HFP`). |
| **AirPods 3 (pin chi tiết L/R/Case BLE)** | Bluetooth Classic + Apple Continuity BLE | **Dời sang v1.1** (theo yêu cầu ưu tiên làm các món khác trước) | Trong v1, nếu kết nối BT thường vẫn dùng được nút BT/Audio & HFP Guard + đọc pin PnP nếu Windows báo; chưa giải mã BLE Continuity L/R/Case. |

## 2. Mục tiêu, Ngoài phạm vi & Anti-Goals

### Mục tiêu (v1)
1. **Pin & sạc chính xác cho gear HID:** Đọc `%` pin và phân biệt `Discharging` / `Charging` / `Full` / `Sleep` / `Disconnected` cho **Logitech G703** (cả dongle và cáp USB, tự gộp 1 mục) và **MonsGeek M1W** (dongle 2.4GHz), cộng thêm hiển thị tự động các thiết bị Bluetooth đang kết nối nếu Windows trả về `DEVPKEY_Bluetooth_Battery`.
2. **Icon khay hệ thống động & cảnh báo:**
   - Icon tray vẽ động hiển thị `%` pin thấp nhất trong các thiết bị **đang kết nối / thức** (đổi màu theo ngưỡng: xanh > 50%, vàng 21–50%, đỏ ≤ 20%; hiện dấu tia sét khi thiết bị hiển thị đang sạc; nếu tất cả đang ngủ/ngắt thì hiện icon xám và giữ `%` gần nhất trong tooltip).
   - Thông báo Windows (`NIF_INFO`) khi pin yếu (mặc định ≤ 20%, chỉ báo 1 lần mỗi chu kỳ xả) và khi sạc đầy 100% (chỉ báo 1 lần mỗi chu kỳ sạc).
3. **Bluetooth & Audio một chạm:**
   - Bật/tắt Bluetooth radio; kết nối/ngắt kết nối nhanh thiết bị audio Bluetooth đã ghép đôi đang hoạt động.
   - Chuyển nhanh đầu ra âm thanh (Loa ↔ Tai nghe) và chọn Mic đầu vào.
   - **Chặn Hands-Free (HFP Guard):** Tự động giữ Mic mặc định ở mic rời và chặn cả **Capture** lẫn **Render `eCommunications`** không bị Windows ép chuyển sang endpoint `Hands-Free`.
4. **Điều khiển nhẹ (v1):**
   - Xem và đổi nhanh mức DPI cho Logitech G703 ngay trên popup.
   - Hiện **OSD CapsLock** gọn, tự mờ sau ~1.2 giây, không cướp focus cửa sổ đang gõ.
5. **Độc lập & vòng đời CLI chuẩn `cua*`:**
   - 1 file `.exe`, zero-config dùng được ngay.
   - Bộ lệnh CLI: `cuagear install`, `cuagear uninstall [--all]`, `cuagear update [--check]`, `cuagear --debug`, `cuagear probe`.

### Ngoài phạm vi (v1)
- **AirPods 3 BLE Continuity (`0x004C`, pin L/R/Case + sạc trong hộp):** dời sang v1.1 theo quyết định của người dùng.
- **OSD Layer cho NEO75:** dời sang v1.1 (firmware VIA chuẩn không chủ động đẩy sự kiện đổi layer qua Raw HID nếu không flash custom QMK).
- macOS, Linux.
- Hỗ trợ đại trà chuột/bàn phím HID của các hãng khác ngoài G703, MonsGeek M1W và chuẩn PnP Bluetooth.
- Chỉnh LED RGB, remap phím/nút chuột, macro, cửa sổ Settings GUI riêng.

### Anti-Goals (thất bại dù tính năng chạy được)
- **Đánh thức / làm hao pin chuột & bàn phím không dây** do poll HID quá dày.
- **Nặng máy / phình dung lượng:** Kéo WebView2, .NET, hoặc vượt ngưỡng cứng **3 MB** binary / ăn nhiều RAM khi chạy nền.
- **Cướp focus bàn phím/chuột** khi OSD CapsLock bật lên hoặc khi cảnh báo pin xuất hiện.
- **Báo lặp thông báo pin yếu / sạc đầy** liên tục trong cùng một chu kỳ.

## 3. Các hướng tiếp cận đã cân nhắc

| Hướng | Mô tả | Đánh đổi | Quyết định |
|---|---|---|---|
| **Hướng A** | Thuần `windows-sys` + Menu chuột phải Win32 native (y hệt `cuago`) | Binary nhẹ nhất (~600 KB–1 MB), nhưng menu tự đóng sau mỗi click (bật BT xong muốn đổi loa/DPI phải mở lại), chỉ hiện text khô không có thanh pin hay nút bấm DPI. | Loại |
| **Hướng B** | Rust workspace (`crates/core` + `crates/app`) + crate **`windows`** (chỉ bật feature tối thiểu) + **Popup Card tự vẽ thuần Win32/Direct2D** | Binary ~1.2–2 MB (ngưỡng cứng 3 MB), RAM nền < 10 MB; bấm chuột trái mở card bo góc Win11 xem thanh pin & thao tác liên tiếp không bị đóng; bấm chuột phải mở menu gọn; gọi COM Core Audio & WinRT Radio an toàn, dễ bảo trì và sẵn sàng mở rộng AirPods BLE ở v1.1. | **Đã chọn** |
| **Hướng C** | WebView2 / Tauri / egui | Binary 5–10 MB+ hoặc RAM tăng 40–80 MB mỗi lần mở popup, trái tinh thần `cua*`. | Loại |

## 4. Kiến trúc hệ thống

### 4.1 Cấu trúc Cargo Workspace (đồng bộ `cuago`)

- **`crates/core`** — Thuần logic, không phụ thuộc Windows API, không kéo dependency nặng, TDD đầy đủ (`cargo test`):
  - `model`: `DeviceId`, `DeviceKind`, `PowerState` (`Discharging`, `Charging`, `Full`, `Sleep`, `Disconnected`), `BatteryDevice`, `DpiState`, `AudioEndpoint`, `AppSnapshot`.
  - `protocol::hidpp`: Đóng gói/giải mã HID++ 2.0 cho Logitech G703:
    - Root `0x0000` (ping + ánh xạ Feature ID → Feature Index).
    - Pin: ưu tiên `0x1004` (Unified Battery), fallback `0x1000` (Battery Status) và `0x1001` (Battery Voltage) — đọc `%` và cờ sạc (`Discharging`, `Charging`, `AlmostFull`, `Full`, `SlowCharging`, lỗi sạc).
    - DPI: `0x2201` (Adjustable DPI) — đọc danh sách mức DPI, DPI hiện tại, đặt DPI mới.
    - Deduplication: khi cả `046D:C090` (cắm dây, `dev_idx = 0xFF`) và `046D:C539` (dongle, `dev_idx = 0x01`) cùng xuất hiện, ưu tiên bản cắm dây và gộp thành 1 mục `G703 LIGHTSPEED`.
  - `protocol::monsgeek`: Đóng gói/giải mã gói Feature Report 65B (`3151:4011` `mi_02`) + Input Notification 4B (`mi_01&col05`). *(Builder kiểm chứng byte thực tế trực tiếp trên dongle đang cắm bằng `cuagear probe` trước khi đóng băng offset.)*
  - `tray_summary`: Tính `%` thấp nhất và trạng thái sạc cho icon tray từ danh sách thiết bị đang hoạt động (`Discharging` / `Charging` / `Full`); bỏ qua thiết bị `Sleep` / `Disconnected` (nếu tất cả đều ngủ/ngắt thì trả về trạng thái `Idle` + giữ tooltip `%` gần nhất).
  - `alerts`: State machine có hysteresis per-device:
    - Pin yếu: kích hoạt đúng 1 lần khi `Discharging` và `% <= low_battery_pct`; reset khi `% > low_battery_pct + 5` hoặc chuyển sang `Charging`/`Full`.
    - Sạc đầy: kích hoạt đúng 1 lần khi chuyển sang `Full` (hoặc `% == 100` trong trạng thái sạc); reset khi rút sạc (`Discharging`) hoặc `% < 95`.
  - `config`:
    - Parser tập con TOML tự viết (không kéo `serde`/`toml`) đọc `%APPDATA%\cuagear\config.toml` (read-only phía app).
    - Lưu trạng thái thao tác UI (`hfp_guard`, `preferred_mic`) vào file riêng do app quản lý `%APPDATA%\cuagear\state.toml` (cùng mô hình tách `config.toml` / `apps.toml` của `cuago`), không bao giờ ghi đè `config.toml` của người dùng.

- **`crates/app`** — Tầng Windows 10/11, UI, CLI (`unsafe` chỉ nằm ở đây, mọi block có `// SAFETY:`):
  - `win::hid`: Liệt kê & I/O HID (`SetupAPI` + `HidD_*` + `ReadFile`/`WriteFile` OVERLAPPED có timeout trên luồng nền riêng) + lắng nghe `WM_DEVICECHANGE` để cập nhật tức thì khi cắm/rút cáp G703 hoặc dongle.
  - `win::bluetooth`:
    - WinRT `Radio` để đọc trạng thái và bật/tắt Bluetooth toàn cục.
    - Kết nối / ngắt kết nối thiết bị Bluetooth đã ghép đôi (`BluetoothApis` / WinRT).
    - Đọc `DEVPKEY_Bluetooth_Battery` qua `CfgMgr32` cho các thiết bị BT đang kết nối có báo pin chuẩn Windows.
  - `win::audio`:
    - `IMMDeviceEnumerator` + `IMMNotificationClient` theo dõi danh sách đầu ra/đầu vào theo thời gian thực.
    - `IPolicyConfig::SetDefaultEndpoint` chuyển nhanh đầu ra (cập nhật đồng thời `eConsole`, `eMultimedia`, và `eCommunications` sang endpoint Stereo/Loa được chọn).
    - **HFP Guard (không cần Admin):** Có cờ chặn vòng lặp nội bộ quanh lời gọi `SetDefaultEndpoint` của chính app. Khi bật, lắng nghe `OnDefaultDeviceChanged` và `OnDeviceStateChanged`:
      - Nếu **Capture** (`eConsole`/`eMultimedia`/`eCommunications`) HOẶC **Render `eCommunications`** bị Windows tự chuyển sang endpoint có tên chứa `Hands-Free`, lập tức chuyển Capture về `preferred_mic` (ví dụ `LCS USB Audio`, hoặc mic không phải HFP đầu tiên đang hoạt động nếu `preferred_mic` bị rút) và giữ Render `eCommunications` ở thiết bị đầu ra Stereo hiện tại.
      - Nếu người dùng chủ động click chọn một Mic khác trong popup: cập nhật `preferred_mic` vào `state.toml` (nếu người dùng cố tình chọn chính Mic `Hands-Free`, tự tạm tắt `hfp_guard` trong phiên để tôn trọng lựa chọn thủ công).
      - Khi click một thiết bị Bluetooth đã ghép đôi nhưng chưa kết nối trong mục Audio (nếu có): kích hoạt kết nối BT, chờ tối đa 8 giây cho endpoint Stereo chuyển sang `DEVICE_STATE_ACTIVE` rồi tự chuyển default audio sang đó.
  - `win::tray`: `Shell_NotifyIconW`, vẽ icon động DPI-aware (16–32px), tooltip tóm tắt pin từng thiết bị, thông báo `NIF_INFO`.
  - `win::popup`: Cửa sổ `WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST` neo ngay phía trên icon khay hệ thống, bo góc Windows 11 (`DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`), tự theo Dark/Light theme hệ thống, vẽ bằng **Direct2D + DirectWrite**, tự ẩn khi click ra ngoài (`WA_INACTIVE`) hoặc bấm `Esc`. Chiều cao cửa sổ co giãn gọn theo số dòng thiết bị thực tế (tối đa ~420px).
  - `win::osd`: Pill nhỏ click-through (`WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`) vẽ bằng Direct2D, hiện giữa-dưới màn hình hiện hành `1.2s` khi `CapsLock` đổi trạng thái (`CAPS ON` / `CAPS OFF`).
  - `cli`, `install`, `update`:
    - Dùng `lexopt`, single-instance Mutex (`Local\cuagear_single_instance`).
    - `cuagear install`: Copy binary sang `%LOCALAPPDATA%\Programs\cuagear\cuagear.exe`, thêm `%LOCALAPPDATA%\Programs\cuagear` vào User `PATH`, đăng ký Task Scheduler tên `cuagear` (`LogonTrigger`, `InteractiveToken`, **`RunLevel = LeastPrivilege`** vì `cuagear` không cần quyền Admin/UIPI như bộ gõ `cuago`).
    - `cuagear uninstall`: Dừng tiến trình đang chạy, gỡ Task Scheduler `cuagear`, xóa thư mục khỏi User `PATH`, tự xóa binary; **giữ lại** `%APPDATA%\cuagear\config.toml`.
    - `cuagear uninstall --all`: Như trên + xóa luôn toàn bộ `%APPDATA%\cuagear\`.
    - `cuagear update [--check]`: Khớp 100% cơ chế `cuago` — kiểm tra redirect `Location` của `https://github.com/truongletann/cuagear/releases/latest` (WinHTTP, không JSON), tải `cuagear.exe` + `cuagear.exe.sig`, xác thực chữ ký raw 64-byte Ed25519 trên toàn bộ nội dung file `cuagear.exe` bằng `ed25519-compact` (khóa công khai nhúng sẵn; nếu chưa tạo khóa thật thì chặn tự cài và báo rõ khi chạy `update`), thay nóng binary.
    - `cuagear --debug`: Chạy kèm log terminal (HID packets, trạng thái pin/sleep, sự kiện Audio/HFP Guard, BT).
    - `cuagear probe`: Quét và in một lần toàn bộ thiết bị HID (`046D`, `3151`, `4E45`), raw response pin/DPI, Bluetooth radio/paired devices, và Audio endpoints để kiểm chứng phần cứng.

- **`crates/release`** *(tùy chọn, tái dùng mẫu của `cuago`)*: Sinh khóa & ký `cuagear.exe.sig` bằng Ed25519 khi phát hành.

### 4.2 Bố cục Popup Card (chuột trái vào tray)

```text
┌────────────────────────────────────┐
│ cuagear             [BT: Bật] [↻]  │
├────────────────────────────────────┤
│ G703 LIGHTSPEED      ⚡ 84% ████░  │
│   DPI: [800] [1600*] [3200]        │
│ MonsGeek M1W            62% ███░░  │
│ (tự thêm dòng nếu có BT khác nối)  │
├────────────────────────────────────┤
│ Loa / Tai nghe                     │
│  ● SMSL USB DAC    ○ Tai nghe BT   │
│ Mic: LCS USB Audio   [Chặn HFP ✓]  │
└────────────────────────────────────┘
```

- **Chuột trái icon tray:** Mở/đóng popup card (đồng thời làm mới nhanh pin 1 lần và nạp lại `config.toml` nếu mtime thay đổi).
- **Chuột phải icon tray:** Menu Win32 nhỏ gọn: *Làm mới*, *Chặn Hands-Free (tick)*, *Mở file config* (tạo sẵn template có comment nếu chưa tồn tại rồi mở bằng editor mặc định), *Khởi động cùng Windows*, *Kiểm tra cập nhật*, *Thoát*.
- **Thiết bị đang ngủ (`Sleep`):** Hiện mờ kèm `%` gần nhất và nhãn `ngủ` (không hiện lỗi, không liên tục đánh thức).
- **Thiết bị Audio thừa (cổng HDMI màn hình LG/HP/Sculptor):** Đưa các thiết bị trong `preferred_outputs` / thiết bị đang active lên trước; ẩn các endpoint khớp `hidden_audio` trong `config.toml` (hoặc gom gọn dưới nút mở rộng).

## 5. Chính sách kỹ thuật & Các quyết định đã chốt

1. **Chống hao pin wireless:**
   - Poll nền HID không dây (G703, M1W) mặc định **60 giây/lần**.
   - Làm mới tức thì khi mở popup, nhận `WM_DEVICECHANGE` (cắm/rút cáp USB), hoặc bấm `[↻]`.
   - Timeout đọc HID ngắn (`150–250ms`); quá hạn thì đánh dấu `Sleep` và giữ `%` gần nhất, không spam retry.
2. **Cấu hình (`%APPDATA%\cuagear\config.toml`, tùy chọn):**
   - Zero-config: không có file vẫn chạy đầy đủ mặc định.
   - Các khóa hỗ trợ: `low_battery_pct = 20`, `poll_interval_secs = 60`, `hfp_guard = true`, `preferred_mic = "LCS USB Audio"`, `preferred_outputs = ["SMSL USB DAC"]`, `hidden_audio = []`, `g703_dpi_presets = [800, 1600, 3200]`, `osd_capslock = true`.
   - Thứ tự ưu tiên runtime: giá trị người dùng vừa đổi trên UI (lưu ở `state.toml`) → `config.toml` → mặc định có sẵn.
3. **Ngân sách kích thước & hiệu năng:**
   - Release profile: `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.
   - Mục tiêu dung lượng **1.2–2.0 MB**, giới hạn cứng **3.0 MB** (đo bằng `cargo bloat`).
   - Không kéo `tokio`, `serde`, `toml`, `reqwest`, `egui`, hay WebView2.
4. **Kiểm thử & chất lượng (đồng bộ `cuago`):**
   - TDD cho toàn bộ `crates/core`.
   - Pass sạch `cargo test --workspace` và `cargo clippy --workspace --all-targets -- -D warnings`.
   - Kiểm chứng phần cứng thật trên máy bằng `cuagear probe` và `cuagear --debug`.

## 6. Phần để lại cho Builder quyết định

- Phiên bản cụ thể và tập feature tối thiểu của crate `windows` tương thích với `rustc 1.100.0` và nằm trong ngân sách dung lượng < 3 MB.
- Kiến trúc luồng & truyền thông điệp giữa các worker (HID, Bluetooth, Core Audio) và vòng lặp Win32 UI (ví dụ `Arc<Mutex<AppState>>` + `PostMessageW(WM_APP_REFRESH)`).
- Bảng màu, spacing, font (`Segoe UI Variable` / `Segoe UI`) cụ thể cho popup Direct2D và OSD CapsLock theo Windows 11 Dark/Light.
- Offset byte chính xác của MonsGeek M1W (`3151:4011`) sau khi chạy probe trực tiếp trên dongle đang cắm.
- Thứ tự chia phase triển khai chi tiết trong kế hoạch thực thi.
