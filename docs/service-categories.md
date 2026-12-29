# Plan: Phân loại Services (System / Applications / Custom / User / Generated)

## Mục tiêu

Thêm phân loại unit systemd theo 5 nhóm UX, kèm **filter chips** trên trang Services. Mục tiêu giúp người dùng tập trung vào service họ quan tâm (Applications) thay vì danh sách hàng trăm unit lõi/generated.

| Chip | Ý nghĩa | Nguồn dữ liệu chính |
|------|---------|---------------------|
| Applications (mặc định) | App cài thêm: nginx, docker, tailscale… | Vendor path + **không** thuộc core OS |
| System | Core OS: systemd-*, dbus, NetworkManager, polkit… | Vendor path + core heuristics / package |
| Custom | User/admin tự thêm | `/etc/systemd/system`, `/usr/local/...` |
| User | Session user units | User manager qua session bus (`systemctl --user`) |
| Generated | Unit sinh động | `/run/systemd/generator*`, state generated… |

**Mặc định UI:** chip **Applications** bật; **Generated** ẩn (chỉ hiện khi chọn chip Generated hoặc All).

---

## Bối cảnh kỹ thuật

- `SystemdClient::list_services()` gọi `ListUnitFiles` → có đường dẫn unit file.
- `UnitSummary` mang `unit_file_path` + `category`.
- Classification thuộc **utils layer**; UI chỉ filter.
- App kết nối cả **system bus** và **session bus**; mọi unit từ user manager (kể cả generated) thuộc category `User`.
- Unit được định danh bằng `UnitId` (scope + tên) vì tên có thể trùng giữa hai scope.

### Ràng buộc

1. **Applications vs System cùng path** (`/usr/lib/systemd/system/`) → heuristic tên unit + (tuỳ chọn) package owner.
2. **Custom vs enable symlink**: definition path từ ListUnitFiles là path unit thật, không phải symlink trong `*.wants/`.
3. Không dùng `systemctl` cho lifecycle; D-Bus giữ nguyên.

---

## Thuật toán phân loại

```text
if scope == User → User

if path under /run/systemd/generator*, transient, or enabled_state generated/transient
    → Generated

if path under /etc/systemd/system/ or /usr/local/lib/systemd/system/
    → Custom

if path under /usr/lib/systemd/system/ or /lib/systemd/system/
    if is_core_os(name) → System
    else → Application

fallback: core name heuristics → System, else Application
```

### Core OS name heuristics

Prefix/tên: `systemd-`, `dbus`, `polkit`, `NetworkManager`, `ModemManager`, `wpa_supplicant`, `accounts-daemon`, `rsyslog`, `cron`, `anacron`, `getty@`, `user@`, `user-runtime-dir@`, …

### Package owner (follow-up)

Map path → package qua dpkg/rpm; gói core (`systemd`, `dbus`, `network-manager`, …) → System.

---

## Thay đổi theo layer

| Layer | Thay đổi |
|-------|----------|
| `models/unit.rs` | `UnitCategory`, fields trên `UnitSummary` |
| `utils/unit_category.rs` | `classify_unit` + tests |
| `dbus/systemd.rs` | Giữ path, gán category |
| `ui/service_list.rs` | Filter chips + CustomFilter |
| `ui/unit_object.rs` | `category()` |

---

## UI

Single-select chips: `Applications | System | Custom | User | Generated | All`, default **Applications**.

Cột **Origin** hiện nhóm của từng unit dạng badge, nên unit trùng tên ở hai scope vẫn phân biệt được.

Trang Timers, Sockets và Paths dùng cùng bộ chip, mặc định **All** vì đa số thuộc nhóm System.

Status bar: filtered count with category label.

---

## Follow-ups

1. Package index (dpkg/rpm) cho System vs App chính xác hơn.
