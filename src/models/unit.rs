//! Systemd unit models.

use std::fmt;

/// Which systemd manager owns a unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnitScope {
    /// The system manager (PID 1), on the system bus.
    #[default]
    System,
    /// The current user's manager (`systemctl --user`), on the session bus.
    User,
}

impl UnitScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::User => "User",
        }
    }
}

/// Unit types the app can list and manage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum UnitKind {
    #[default]
    Service,
    Timer,
    Socket,
    Path,
}

impl UnitKind {
    pub const ALL: [Self; 4] = [Self::Service, Self::Timer, Self::Socket, Self::Path];

    /// Unit type from the name's suffix; `None` for types the app does not manage.
    pub fn from_name(name: &str) -> Option<Self> {
        let (_, suffix) = name.rsplit_once('.')?;
        Self::ALL.into_iter().find(|kind| kind.suffix() == suffix)
    }

    /// Name suffix without the dot.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Timer => "timer",
            Self::Socket => "socket",
            Self::Path => "path",
        }
    }

    /// Page title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Service => "Services",
            Self::Timer => "Timers",
            Self::Socket => "Sockets",
            Self::Path => "Paths",
        }
    }

    /// Lower-case plural for running text.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Service => "services",
            Self::Timer => "timers",
            Self::Socket => "sockets",
            Self::Path => "paths",
        }
    }
}

/// Properties specific to one unit type. Times are µs since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitProps {
    Service {
        main_pid: u32,
        memory_bytes: Option<u64>,
        exec_start: String,
    },
    Timer {
        next: Option<u64>,
        last: Option<u64>,
        schedule: Vec<String>,
        persistent: bool,
    },
    Socket {
        listen: Vec<String>,
        connections: u32,
        accepted: u32,
        accept: bool,
    },
    Path {
        watches: Vec<String>,
    },
}

/// Identity of a unit. Names alone are ambiguous: `dbus.service`, for example,
/// commonly exists on both the system and the user manager.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnitId {
    pub scope: UnitScope,
    pub name: String,
}

impl fmt::Display for UnitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.scope {
            UnitScope::System => f.write_str(&self.name),
            UnitScope::User => write!(f, "{} (user)", self.name),
        }
    }
}

/// UX category for filtering services in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitCategory {
    /// Core OS / distro infrastructure (systemd-*, dbus, NetworkManager, …).
    System,
    /// Packaged applications (nginx, docker, tailscale, …).
    Application,
    /// Admin or manually installed units (`/etc`, `/usr/local`).
    Custom,
    /// User-session units (`systemctl --user`).
    User,
    /// Generator / transient / runtime units.
    Generated,
}

impl UnitCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Application => "application",
            Self::Custom => "custom",
            Self::User => "user",
            Self::Generated => "generated",
        }
    }

    /// Short chip / status label.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Application => "Applications",
            Self::Custom => "Custom",
            Self::User => "User",
            Self::Generated => "Generated",
        }
    }

    /// Badge text in the Origin column.
    pub fn origin(self) -> &'static str {
        match self {
            Self::Application => "Application",
            other => other.label(),
        }
    }

    /// Singular noun for status bar (“1 system service”).
    pub fn singular(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Application => "application",
            Self::Custom => "custom",
            Self::User => "user",
            Self::Generated => "generated",
        }
    }
}

/// Summary row for the unit list.
#[derive(Debug, Clone)]
pub struct UnitSummary {
    pub scope: UnitScope,
    pub name: String,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub unit_path: String,
    pub enabled_state: String,
    /// Absolute path of the unit file from ListUnitFiles / FragmentPath.
    pub unit_file_path: String,
    pub category: UnitCategory,
    /// Units this one activates (timers, sockets and paths).
    pub triggers: Vec<String>,
    /// Type-specific columns; `None` for services and units that are not loaded.
    pub props: Option<UnitProps>,
}

/// Visual tone for unit state labels in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateTone {
    /// Healthy / running / enabled.
    Success,
    /// In transition or caution.
    Warning,
    /// Failed / masked / error.
    Error,
    /// Inactive / disabled / idle.
    Muted,
    /// Default foreground.
    Normal,
}

impl UnitSummary {
    pub fn id(&self) -> UnitId {
        UnitId {
            scope: self.scope,
            name: self.name.clone(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.active_state == "active"
    }

    pub fn status_label(&self) -> String {
        format!("{} / {}", self.active_state, self.sub_state)
    }

    /// Tone for ActiveState (active, failed, inactive, …).
    pub fn active_state_tone(&self) -> StateTone {
        match self.active_state.as_str() {
            "active" => StateTone::Success,
            "failed" => StateTone::Error,
            "activating" | "deactivating" | "reloading" => StateTone::Warning,
            "inactive" => StateTone::Muted,
            _ => StateTone::Normal,
        }
    }

    /// Tone for SubState (running, dead, failed, …).
    pub fn sub_state_tone(&self) -> StateTone {
        match self.sub_state.as_str() {
            "running" | "listening" | "plugged" | "mounted" | "waiting" => StateTone::Success,
            "failed" | "auto-restart" => StateTone::Error,
            "dead" | "exited" => StateTone::Muted,
            "start-pre"
            | "start"
            | "start-post"
            | "reload"
            | "stop"
            | "stop-watchdog"
            | "stop-sigterm"
            | "stop-sigkill"
            | "stop-post"
            | "final-sigterm"
            | "final-sigkill"
            | "auto-restart-queued"
            | "cleaning" => StateTone::Warning,
            _ => StateTone::Normal,
        }
    }

    /// Tone for unit-file enablement state.
    pub fn enabled_state_tone(&self) -> StateTone {
        match self.enabled_state.as_str() {
            "enabled" | "enabled-runtime" => StateTone::Success,
            "disabled" => StateTone::Muted,
            "masked" | "masked-runtime" => StateTone::Error,
            "static" | "indirect" | "generated" | "transient" | "alias" => StateTone::Normal,
            _ => StateTone::Normal,
        }
    }
}

/// Full detail for the selected unit.
#[derive(Debug, Clone)]
pub struct UnitDetail {
    pub scope: UnitScope,
    pub name: String,
    pub description: String,
    pub active_state: String,
    pub sub_state: String,
    pub load_state: String,
    pub can_reload: bool,
    /// Units this one activates (timers, sockets and paths).
    pub triggers: Vec<String>,
    pub props: UnitProps,
    pub fragment_path: String,
    pub enabled_state: String,
    pub unit_path: String,
}

impl UnitDetail {
    pub fn id(&self) -> UnitId {
        UnitId {
            scope: self.scope,
            name: self.name.clone(),
        }
    }
}

/// Actions that can be performed on a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

impl ServiceAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Reload => "reload",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::Reload => "Reload",
            Self::Enable => "Enable",
            Self::Disable => "Disable",
        }
    }

    /// Freedesktop symbolic icon name for toolbar/action buttons.
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Start => "media-playback-start-symbolic",
            Self::Stop => "media-playback-stop-symbolic",
            Self::Restart => "system-reboot-symbolic",
            Self::Reload => "view-refresh-symbolic",
            Self::Enable => "list-add-symbolic",
            Self::Disable => "list-remove-symbolic",
        }
    }

    /// Short user-facing description for tooltips.
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Start => "Start this unit",
            Self::Stop => "Stop this unit",
            Self::Restart => "Restart this unit (stop, then start)",
            Self::Reload => "Reload unit configuration without a full restart",
            Self::Enable => "Enable this unit to start automatically",
            Self::Disable => "Stop this unit from starting automatically",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(active: &str, sub: &str, enabled: &str) -> UnitSummary {
        UnitSummary {
            scope: UnitScope::System,
            name: "test.service".into(),
            description: "Test".into(),
            load_state: "loaded".into(),
            active_state: active.into(),
            sub_state: sub.into(),
            unit_path: "/".into(),
            enabled_state: enabled.into(),
            unit_file_path: String::new(),
            category: UnitCategory::Application,
            triggers: Vec::new(),
            props: None,
        }
    }

    #[test]
    fn active_state_tones_map_known_values() {
        assert_eq!(
            summary("active", "running", "enabled").active_state_tone(),
            StateTone::Success
        );
        assert_eq!(
            summary("failed", "failed", "enabled").active_state_tone(),
            StateTone::Error
        );
        assert_eq!(
            summary("activating", "start", "enabled").active_state_tone(),
            StateTone::Warning
        );
        assert_eq!(
            summary("inactive", "dead", "disabled").active_state_tone(),
            StateTone::Muted
        );
    }

    #[test]
    fn sub_and_enabled_state_tones_map_known_values() {
        assert_eq!(
            summary("active", "running", "enabled").sub_state_tone(),
            StateTone::Success
        );
        assert_eq!(
            summary("inactive", "dead", "disabled").sub_state_tone(),
            StateTone::Muted
        );
        assert_eq!(
            summary("failed", "failed", "enabled").sub_state_tone(),
            StateTone::Error
        );
        assert_eq!(
            summary("active", "running", "enabled").enabled_state_tone(),
            StateTone::Success
        );
        assert_eq!(
            summary("inactive", "dead", "disabled").enabled_state_tone(),
            StateTone::Muted
        );
        assert_eq!(
            summary("inactive", "dead", "masked").enabled_state_tone(),
            StateTone::Error
        );
    }

    #[test]
    fn kind_comes_from_the_name_suffix() {
        assert_eq!(UnitKind::from_name("a.b.timer"), Some(UnitKind::Timer));
        assert_eq!(UnitKind::from_name("x@1.service"), Some(UnitKind::Service));
        assert_eq!(UnitKind::from_name("dbus.socket"), Some(UnitKind::Socket));
        assert_eq!(UnitKind::from_name("cups.path"), Some(UnitKind::Path));
        assert_eq!(UnitKind::from_name("home.mount"), None);
        assert_eq!(UnitKind::from_name("service"), None);
    }

    #[test]
    fn ids_with_same_name_differ_by_scope() {
        let system = summary("active", "running", "enabled");
        let user = UnitSummary {
            scope: UnitScope::User,
            ..system.clone()
        };
        assert_ne!(system.id(), user.id());
        assert_eq!(system.id().to_string(), "test.service");
        assert_eq!(user.id().to_string(), "test.service (user)");
    }

    #[test]
    fn status_label_joins_active_and_sub_state() {
        assert_eq!(
            summary("active", "running", "enabled").status_label(),
            "active / running"
        );
    }
}
