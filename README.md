<p>
  <img src="assets/logo.svg" alt="cuagear logo" width="64" height="64" />
</p>

# cuagear

Ứng dụng khay hệ thống Windows 10/11 viết bằng Rust thuần (một file `.exe` duy nhất ~465 KB, không phụ thuộc runtime ngoài) giúp theo dõi pin ngoại vi, điều khiển Bluetooth, âm thanh nhanh và chỉnh DPI / LED chuột trực tiếp.

- Trang giới thiệu: https://core47.xyz/tools/cuagear
- Nền tảng: Windows 10/11 (x64)

## Tính năng chính

- **Theo dõi pin & trạng thái sạc:**
  - **Logitech G703 LIGHTSPEED** (dây `046D:C090` & dongle `046D:C539`, HID++ 2.0 `0x1001`): đọc % pin, sạc/đầy, **đổi DPI nhanh** (`0x2201`) và **chỉnh màu LED RGB trực tiếp** (`0x8071` + `0x8100`: `Tắt`, `Trắng`, kéo dải cầu vồng trực tiếp, `Cycle`, `Pin` tự đổi màu theo % pin).
  - **MonsGeek M1W** (`3151:4011` dongle): đọc % pin, trạng thái sạc (`0xF7`) và nhận diện tắt/ngủ chính xác qua RF ping (`0x8F`).
  - **AirPods 3** (và các dòng AirPods qua BLE Apple Continuity `0x004C`): đọc pin **Trái (`L`) / Phải (`R`) / Hộp (`Hộp`)** cùng trạng thái đang sạc độc lập ngay cả khi chưa kết nối âm thanh.
  - **Ghim thiết bị lên khay hệ thống:** icon tray Direct2D 64×64 sắc nét; tự chọn thiết bị pin thấp nhất hoặc bấm vào tên thiết bị để ghim cố định lên khay.
  - **Cảnh báo pin theo nhiều mốc:** mặc định `[20, 10, 5]` (kể cả hộp sạc AirPods yếu) và thông báo khi sạc đầy `100%`.
- **Bluetooth & Âm thanh nhanh:**
  - Bật/tắt Bluetooth Radio, kết nối/ngắt nhanh thiết bị đã ghép đôi.
  - Đổi nhanh loa / tai nghe / micro ngay trên popup Direct2D theo giao diện Windows 11 Fluent (tự đồng bộ Light/Dark mode).
  - **Chặn Hands-Free (HFP Guard):** tự động giữ micro ưu tiên và tránh Windows ép tai nghe Bluetooth sang profile Hands-Free bị rè tiếng.
- **OSD CapsLock:** hiển thị thông báo nổi click-through gọn nhẹ khi bật/tắt CapsLock (hữu ích cho bàn phím không có đèn báo như NEO75).

## Cài đặt & sử dụng

### Cài nhanh (PowerShell — không cần quyền Admin)
```powershell
irm https://raw.githubusercontent.com/truongletann/cuagear/main/scripts/install.ps1 | iex
```

### Build từ mã nguồn
```powershell
cargo build --release -p cuagear
```

### Các lệnh CLI
```powershell
cuagear install            # Cài vào %LOCALAPPDATA%\Programs\cuagear, thêm PATH và tự khởi động cùng Windows
cuagear uninstall          # Gỡ cài đặt (giữ lại config.toml)
cuagear uninstall --all    # Gỡ cài đặt và xóa toàn bộ cấu hình
cuagear probe              # Quét và in thông tin HID / BLE AirPods / Bluetooth / Audio hiện tại
cuagear update --check     # Kiểm tra bản phát hành mới trên GitHub Releases
cuagear --debug            # Chạy kèm log debug trên console
```

Cấu hình người dùng nằm tại `%APPDATA%\cuagear\config.toml` (có thể mở nhanh từ menu chuột phải trên icon khay).
