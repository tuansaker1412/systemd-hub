# Tổng Quan Codebase

## Mục Tiêu Dự Án

Systemd Hub là ứng dụng desktop Linux native để quản lý `systemd` services. Dự án dùng Rust, GTK 4, libadwaita, zbus, Tokio, anyhow và tracing. Ứng dụng không dùng Electron, Tauri hoặc web frontend.

Mục tiêu chính là tạo một công cụ hệ thống nhẹ, nhanh, có giao diện native và giao tiếp với `systemd` qua D-Bus thay vì gọi `systemctl`.

## Kiến Trúc Tổng Thể

Codebase đi theo kiến trúc phân lớp:

```text
GTK/libadwaita UI
        |
Application Window
        |
Service Layer
        |
D-Bus / journal / procfs
        |
systemd, journalctl, Linux system files
```

Quy tắc quan trọng: UI không được gọi D-Bus trực tiếp. Mọi thao tác với `systemd` phải đi qua `src/services/`, sau đó service layer mới gọi `src/dbus/`.

## Cấu Trúc Thư Mục

```text
src/
  main.rs              # entrypoint, tracing, Tokio runtime dùng chung
  app/                 # Adw.Application và cửa sổ chính
  ui/                  # GTK widgets, list, detail, logs, dashboard, sidebar
  services/            # business logic và async orchestration
  dbus/                # zbus client cho org.freedesktop.systemd1
  models/              # kiểu dữ liệu domain
  utils/               # helper định dạng
data/                  # desktop integration
docs/                  # tài liệu thiết kế và MVP
```

## Runtime Và Luồng Async

`src/main.rs` tạo một Tokio runtime toàn tiến trình bằng `once_cell::sync::Lazy`. Các tác vụ D-Bus và đọc journal chạy trên runtime này để tránh khóa GTK main loop.

Trong `src/app/window.rs`, cửa sổ chính spawn task vào `RUNTIME`, nhận kết quả qua `async_channel`, rồi cập nhật UI bằng `glib::spawn_future_local`. Cách này giữ UI responsive và đảm bảo cập nhật widget diễn ra trên GLib main loop.

## Application Layer

`src/app/application.rs` định nghĩa `SystemdHubApplication`. `src/app/window.rs` là trung tâm điều phối UI:

- dựng layout `Sidebar | Service List | Detail + Logs`;
- xử lý shortcut như refresh services và refresh logs;
- lưu service đang được chọn;
- gọi `UnitService`, `SystemInfoService`, `JournalService`;
- hiển thị lỗi và trạng thái qua `ToastOverlay`.

## UI Layer

`src/ui/` chỉ chịu trách nhiệm hiển thị và phát signal:

- `dashboard.rs`: hiển thị hostname, OS, kernel, uptime.
- `service_list.rs`: danh sách service, search, sort, selection.
- `service_detail.rs`: thông tin chi tiết và các nút action.
- `log_viewer.rs`: journal logs, filter, follow mode, copy.
- `sidebar.rs`: điều hướng giữa Dashboard và Services.
- `unit_object.rs`: object wrapper để bind dữ liệu service vào GTK model/view.

UI layer không biết chi tiết D-Bus, Polkit hoặc systemd proxy.

## Service Layer

`src/services/units.rs` cung cấp `UnitService`, facade cho list, detail và lifecycle action. Service này cache `SystemdClient` trong `Arc<Mutex<Option<_>>>` và khởi tạo D-Bus connection khi cần.

`src/services/system_info.rs` đọc thông tin host từ `/etc/hostname`, `/etc/os-release`, `/proc/version` và `/proc/uptime`.

`src/services/journal.rs` đọc log bằng `journalctl -u <unit> --no-pager -n <lines> --output=short-iso`. Đây là ngoại lệ được MVP cho phép vì chỉ dùng cho log reading.

## D-Bus Layer

`src/dbus/systemd.rs` định nghĩa zbus proxy cho:

- `org.freedesktop.systemd1.Manager`;
- `org.freedesktop.systemd1.Unit`;
- `org.freedesktop.systemd1.Service`.

`SystemdClient` hỗ trợ:

- `list_services()`: gọi `ListUnits` và `ListUnitFiles`, lọc `.service`;
- `get_unit_detail()`: đọc ActiveState, SubState, MainPID, memory, ExecStart, unit file;
- `perform_action()`: Start, Stop, Restart, Reload, Enable, Disable.

Enable/Disable gọi `EnableUnitFiles` hoặc `DisableUnitFiles`, sau đó reload systemd manager.

## Domain Models

`src/models/unit.rs` chứa:

- `UnitScope` / `UnitId`: scope (System/User) và định danh unit gồm scope + tên. Không so sánh unit chỉ bằng tên vì hai scope có thể trùng tên.
- `UnitKind`: Service, Timer, Socket, Path; suy ra từ đuôi tên unit.
- `UnitProps`: thuộc tính riêng của từng loại (PID, lịch chạy, địa chỉ lắng nghe, đường dẫn theo dõi).
- `UnitSummary`: dữ liệu cho từng dòng trong service list.
- `UnitDetail`: dữ liệu đầy đủ cho service đang chọn.
- `ServiceAction`: enum cho Start, Stop, Restart, Reload, Enable, Disable.

Các model nên giữ logic domain nhỏ, ví dụ `status_label()` hoặc `is_running()`, không chứa logic UI hoặc D-Bus.

## Tính Năng MVP Hiện Có

- Dashboard hệ thống.
- Danh sách `.service` unit.
- Phân loại service (filter chips): Applications (mặc định), System, Custom, User, Generated, All.
- Tab File: xem và sửa unit file (`src/services/unit_files.rs`). File tự viết sửa trực tiếp, còn lại dùng drop-in `override.conf`; không bao giờ sửa file của package.
- Hỏi trước khi Stop/Restart/Disable unit quan trọng, và trước khi Stop/Restart kéo theo unit khác đang chạy (`src/utils/critical.rs`).
- Đồ thị phụ thuộc quanh một unit: quan hệ trong `src/models/dependency.rs`, bố cục trong `src/utils/graph_layout.rs`, hộp thoại trong `src/ui/dependency_graph.rs`. `After`/`Before` chỉ là thứ tự nên không tính là phụ thuộc.
- Trang Timers, Sockets, Paths dùng chung danh sách và panel chi tiết với Services, chỉ đổi `UnitKind` và cột.
- Chi tiết unit; mở được unit do timer/socket/path kích hoạt.
- Start, Stop, Restart, Reload, Enable, Disable qua D-Bus.
- Log viewer qua `journalctl`.
- Search, refresh, follow logs.
- Settings: theme System / Light / Dark (lưu XDG config).
- About: logo, version, developer, repo và issues.
- Giao diện libadwaita (theme theo hệ thống hoặc ép Light/Dark).

### Phân loại service

`UnitCategory` gắn trên mỗi `UnitSummary` sau `list_services`:

| Category | Cách nhận biết |
|----------|----------------|
| System | Vendor path (`/usr/lib`, `/lib`) + heuristic tên core OS |
| Application | Vendor path nhưng không phải core (mặc định chip) |
| Custom | `/etc/systemd/system`, `/usr/local/lib/systemd/...` |
| User | Unit từ user manager (session bus), kể cả unit do generator tạo |
| Generated | `/run/systemd/generator*`, state `generated`/`transient` |

Logic thuần trong `src/utils/unit_category.rs`; UI chỉ filter theo chip.

## Lệnh Phát Triển

```bash
cargo build
cargo run
RUST_LOG=debug cargo run
cargo test
cargo fmt --check
cargo clippy --all-targets --all-features
```

Yêu cầu hệ thống: Linux có systemd, Rust stable, GTK 4.12+, libadwaita 1.5+ và các package native như `pkg-config`, `libgtk-4-dev`, `libadwaita-1-dev`.

## Quy Tắc Khi Mở Rộng

- Không gọi `systemctl` cho lifecycle action; dùng D-Bus qua zbus.
- Không để UI truy cập trực tiếp `src/dbus/`.
- Không chạy tác vụ blocking trên GTK main loop.
- Luôn trả lỗi bằng `anyhow::Result` ở service/dbus layer.
- Log lỗi quan trọng bằng `tracing`.
- Giữ module nhỏ, tập trung đúng trách nhiệm.
- Với tính năng liên quan quyền hệ thống, kiểm tra tác động Polkit và system bus. User services thường không hỏi mật khẩu.
- Ghi file hệ thống chỉ qua `pkexec` trong service layer, không qua shell, và chỉ tới đường dẫn app tự tính.
- `systemd-analyze verify --user` ghi đè socket của user manager đang chạy; luôn đặt `XDG_RUNTIME_DIR` riêng như trong `unit_files.rs`.

## Điểm Cần Lưu Ý

Service actions có thể kích hoạt Polkit authentication. Journal và unit metadata có thể chứa thông tin nhạy cảm, vì vậy cần cẩn thận khi log, chụp màn hình hoặc tạo fixture test.
