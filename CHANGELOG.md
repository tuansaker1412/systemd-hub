# Changelog

All notable changes to **Systemd Hub** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-29

User services, timers, sockets and paths, a unit file editor, and a dependency graph.

### Added

- **User services** (`systemctl --user`): the **User** chip now lists units from the user manager, with details, lifecycle actions, enable/disable, and logs
- **Scope** row (System / User) in the service detail panel
- **Timers**, **Sockets**, and **Paths** pages for system and user units, with next/last run, listen addresses, watched paths, and the unit each one activates
- Button in the detail panel to jump from a timer, socket, or path to the unit it activates
- **Origin** badge column in the unit list
- **File** tab showing a unit's file and drop-ins, with an editor: units you wrote are edited in place, everything else through `override.conf`, so vendor files are never changed
- Edits are checked with `systemd-analyze verify` before saving; system files are written through `pkexec`
- **Remove Override** returns a unit to its original settings
- **Dependencies** graph for each unit: what needs it, what it needs, and how strongly, with click-through and Back
- Stopping or restarting a unit first lists the running units that go down with it
- Confirmation before stopping, restarting, or disabling units the session or network depends on
- Warning before unsaved edits are lost

### Changed

- Units are identified by scope and name, so same-named system and user services (e.g. `dbus.service`) are kept apart
- If one manager is unreachable, services from the other are still listed and a warning is shown
- A pending Polkit dialog no longer blocks listing, details, or other actions

### Fixed

- Service list no longer jumps back to the open service while scrolling
- Refreshing the service list keeps the current scroll position
- Clicking a column header now sorts the list
- Jumping to a unit of the kind already shown reloads the list and scrolls to it
- **Reload** is only enabled for units that support it

## [0.1.3] - 2026-07-17

Packaging and branding fix so installed releases show the Systemd Hub logo.

### Fixed

- Install the app icon into the FreeDesktop hicolor theme for **`.deb`**, **`.rpm`**, and **tarball** packages (`share/icons/hicolor/scalable/apps/systemd-hub.svg`)
- Desktop launcher / menu no longer falls back to a generic icon after package install
- About dialog `application_icon` now uses `systemd-hub` instead of `application-x-executable`

### Changed

- Application version bumped to **0.1.3**
- Tarball `INSTALL.txt` and release notes document user-local and system icon install paths
- deb/rpm refresh desktop database and icon cache in post-install hooks

## [0.1.2] - 2026-07-17

First packaged release after the initial MVP. Includes settings, About, branding, packaging, and CI.

### Added

- **Settings** sidebar page with application theme selection:
  - System (follow desktop preference)
  - Light
  - Dark
  - Preference persisted under `~/.config/systemd-hub/settings` and applied via `AdwStyleManager` on startup
- **About** sidebar page with app logo, version, description, and details
- Developer credit **Ngọc Tuấn** with profile link <https://github.com/tuansaker1412>
- Project links on About (and About dialog):
  - Repository: <https://github.com/tuansaker1412/systemd-hub>
  - Issues: <https://github.com/tuansaker1412/systemd-hub/issues>
- Pointer cursor on clickable About link rows
- App logo branding on the Dashboard
- GitHub Actions **CI** (`fmt`, `clippy`, `test`, `build`) and **Release** workflows
- Multi-distro packaging scripts and artifacts:
  - AppImage
  - `.deb` (Ubuntu / Debian)
  - `.rpm` (Fedora)
  - portable `.tar.gz`
- Collapsible services inspector (Details / Logs) layout improvements

### Fixed

- Clippy warnings that blocked CI
- Rustfmt formatting for CI `fmt` check

### Changed

- Application version bumped to **0.1.2**
- About dialog metadata aligned with the About page (developer, website, issue URL, links)

## [0.1.0] - 2026-07-16

Initial MVP of Systemd Hub.

### Added

- Native GTK 4 + libadwaita desktop shell
- System dashboard (hostname, OS, kernel, uptime)
- Service list for loaded `.service` units with search, sort, and refresh
- Service detail view (ActiveState, SubState, PID, memory, ExecStart, unit file)
- Lifecycle actions over D-Bus: Start, Stop, Restart, Reload, Enable, Disable
- Journal log viewer via `journalctl` (filter, copy, refresh, follow)
- Shared Tokio runtime for async D-Bus / journal work off the GTK main loop
- Toast feedback for actions and errors
- Keyboard shortcuts: `Ctrl+Q`, `Ctrl+R`, `Ctrl+Shift+R`

[Unreleased]: https://github.com/tuansaker1412/systemd-hub/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/tuansaker1412/systemd-hub/releases/tag/v0.2.0
[0.1.3]: https://github.com/tuansaker1412/systemd-hub/releases/tag/v0.1.3
[0.1.2]: https://github.com/tuansaker1412/systemd-hub/releases/tag/v0.1.2
[0.1.0]: https://github.com/tuansaker1412/systemd-hub/releases/tag/v0.1.0
