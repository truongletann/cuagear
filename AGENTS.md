# AGENTS.md — `cuagear`

Tiện ích khay hệ thống Windows 10/11 thuần Rust, 1 file `.exe` gọn nhẹ: theo dõi pin & sạc ngoại vi (Logitech G703, MonsGeek M1W, BT PnP), bật/tắt Bluetooth, chuyển nhanh Audio & chặn Hands-Free (HFP Guard), đổi DPI chuột và OSD CapsLock.

Thiết kế: `docs/superpowers/specs/2026-12-26-cuagear-design.md`.

## Kiến trúc (Cargo Workspace)
- `crates/core` — Domain model, protocol HID++ 2.0 / MonsGeek M1W, tray summary, alert hysteresis, TOML subset config/state. **Không phụ thuộc OS, không dependency ngoài.**
- `crates/app` — CLI, Win32 tray, Direct2D popup & CapsLock OSD, HID/Bluetooth/Core Audio adapter, `install`/`uninstall`/`update`/`probe`.

## Nguyên tắc bắt buộc
- Ngân sách binary release: mục tiêu **1.2–2.0 MB**, giới hạn cứng **3.0 MB**. Không kéo `tokio`, `serde`, `toml`, `reqwest`, `egui`, hay WebView2.
- `unsafe`: chỉ trong `crates/app` (tầng Windows), mọi block có comment `// SAFETY: ...`.
- TDD cho `crates/core` và các pure policy reducer trong `crates/app`.
- Trước khi báo xong: `cargo test --workspace` và `cargo clippy --workspace --all-targets -- -D warnings` phải pass sạch.
- Kiểm chứng phần cứng thật trên máy bằng `cuagear probe` và `cuagear --debug`.
