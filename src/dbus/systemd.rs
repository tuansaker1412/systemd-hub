//! zbus client for org.freedesktop.systemd1.

use anyhow::{Context, Result};
use std::collections::HashMap;
use zbus::names::InterfaceName;
use zbus::proxy;
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::zvariant::{DynamicType, OwnedObjectPath};
use zbus::Connection;

use crate::models::{
    is_relation_property, RelationProperties, ServiceAction, UnitDetail, UnitKind, UnitProps,
    UnitScope, UnitSummary,
};
use crate::utils::{classify_unit, format_duration, next_elapse, timestamp};

/// Tuple returned by Manager.ListUnits.
type UnitTuple = (
    String,          // name
    String,          // description
    String,          // load_state
    String,          // active_state
    String,          // sub_state
    String,          // following
    OwnedObjectPath, // unit_path
    u32,             // job_id
    String,          // job_type
    OwnedObjectPath, // job_path
);

/// systemd ExecStart property entry: (path, argv, ignore_failure, start_ts, exit_ts, pid, code, status)
type ExecStartEntry = (String, Vec<String>, bool, u64, u64, u32, i32, i32);

#[proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
/// Read-only Manager methods.
///
/// Lifecycle / enable / disable / daemon-reload **must not** be declared here.
/// They go through [`SystemdClient::perform_action`] → [`call_interactive`] so
/// Polkit can show an authentication dialog (`AllowInteractiveAuth`).
trait Manager {
    async fn list_units(&self) -> zbus::Result<Vec<UnitTuple>>;

    async fn get_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;

    /// Load a unit into memory (even if inactive/disabled) and return its object path.
    #[zbus(name = "LoadUnit")]
    async fn load_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;

    #[zbus(name = "GetUnitFileState")]
    async fn get_unit_file_state(&self, file: &str) -> zbus::Result<String>;

    /// Returns (unit_file_path, enable_state) pairs.
    #[zbus(name = "ListUnitFiles")]
    async fn list_unit_files(&self) -> zbus::Result<Vec<(String, String)>>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1"
)]
trait Unit {
    #[zbus(property)]
    fn id(&self) -> zbus::fdo::Result<String>;

    #[zbus(property)]
    fn description(&self) -> zbus::fdo::Result<String>;

    #[zbus(property, name = "ActiveState")]
    fn active_state(&self) -> zbus::fdo::Result<String>;

    #[zbus(property, name = "SubState")]
    fn sub_state(&self) -> zbus::fdo::Result<String>;

    #[zbus(property, name = "LoadState")]
    fn load_state(&self) -> zbus::fdo::Result<String>;

    #[zbus(property, name = "FragmentPath")]
    fn fragment_path(&self) -> zbus::fdo::Result<String>;

    #[zbus(property, name = "DropInPaths")]
    fn drop_in_paths(&self) -> zbus::fdo::Result<Vec<String>>;

    #[zbus(property, name = "CanReload")]
    fn can_reload(&self) -> zbus::fdo::Result<bool>;

    #[zbus(property, name = "Triggers")]
    fn triggers(&self) -> zbus::fdo::Result<Vec<String>>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Service",
    default_service = "org.freedesktop.systemd1"
)]
trait Service {
    #[zbus(property, name = "MainPID")]
    fn main_pid(&self) -> zbus::fdo::Result<u32>;

    #[zbus(property, name = "MemoryCurrent")]
    fn memory_current(&self) -> zbus::fdo::Result<u64>;

    #[zbus(property, name = "ExecStart")]
    fn exec_start(&self) -> zbus::fdo::Result<Vec<ExecStartEntry>>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Timer",
    default_service = "org.freedesktop.systemd1"
)]
trait Timer {
    #[zbus(property, name = "NextElapseUSecRealtime")]
    fn next_elapse_realtime(&self) -> zbus::fdo::Result<u64>;

    #[zbus(property, name = "NextElapseUSecMonotonic")]
    fn next_elapse_monotonic(&self) -> zbus::fdo::Result<u64>;

    #[zbus(property, name = "LastTriggerUSec")]
    fn last_trigger(&self) -> zbus::fdo::Result<u64>;

    /// (base, calendar expression, next elapse)
    #[zbus(property, name = "TimersCalendar")]
    fn timers_calendar(&self) -> zbus::fdo::Result<Vec<(String, String, u64)>>;

    /// (base, offset, next elapse)
    #[zbus(property, name = "TimersMonotonic")]
    fn timers_monotonic(&self) -> zbus::fdo::Result<Vec<(String, u64, u64)>>;

    #[zbus(property, name = "Persistent")]
    fn persistent(&self) -> zbus::fdo::Result<bool>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Socket",
    default_service = "org.freedesktop.systemd1"
)]
trait Socket {
    /// (type, address)
    #[zbus(property, name = "Listen")]
    fn listen(&self) -> zbus::fdo::Result<Vec<(String, String)>>;

    #[zbus(property, name = "NConnections")]
    fn n_connections(&self) -> zbus::fdo::Result<u32>;

    #[zbus(property, name = "NAccepted")]
    fn n_accepted(&self) -> zbus::fdo::Result<u32>;

    #[zbus(property, name = "Accept")]
    fn accept(&self) -> zbus::fdo::Result<bool>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Path",
    default_service = "org.freedesktop.systemd1"
)]
trait Path {
    /// (condition, path)
    #[zbus(property, name = "Paths")]
    fn paths(&self) -> zbus::fdo::Result<Vec<(String, String)>>;
}

/// Files systemd loaded a unit from.
pub struct UnitSources {
    pub fragment: String,
    pub drop_ins: Vec<String>,
    pub active: bool,
}

/// Thin async client around one systemd manager (system or user).
///
/// Cloning is cheap: clones share the same D-Bus connection.
#[derive(Clone)]
pub struct SystemdClient {
    connection: Connection,
    scope: UnitScope,
}

impl SystemdClient {
    pub async fn connect(scope: UnitScope) -> Result<Self> {
        let connection = match scope {
            UnitScope::System => Connection::system()
                .await
                .context("failed to connect to the system D-Bus")?,
            UnitScope::User => Connection::session()
                .await
                .context("failed to connect to the session D-Bus")?,
        };
        Ok(Self { connection, scope })
    }

    /// List installed units of one kind (loaded + unit files).
    ///
    /// `ListUnits` only returns units currently in memory. A disabled inactive
    /// unit is often unloaded and would disappear from the UI after disable.
    /// Merging with `ListUnitFiles` keeps those units visible (inactive/dead).
    ///
    /// Services need no extra columns; for other kinds the type-specific
    /// properties of loaded units are read concurrently.
    pub async fn list_units(&self, kind: UnitKind) -> Result<Vec<UnitSummary>> {
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;

        let units = manager.list_units().await.context("ListUnits failed")?;

        // path → enable state for every installed unit file.
        let unit_files = match manager.list_unit_files().await {
            Ok(files) => files,
            Err(e) => {
                tracing::warn!(error = %e, "ListUnitFiles failed; showing loaded units only");
                Vec::new()
            }
        };

        let mut merged = merge_units(self.scope, kind, unit_files, units);
        if kind != UnitKind::Service {
            self.load_columns(kind, &mut merged).await;
        }
        Ok(merged)
    }

    /// Fill `triggers` and `props`. A unit that fails keeps empty columns.
    async fn load_columns(&self, kind: UnitKind, units: &mut [UnitSummary]) {
        let mut tasks = tokio::task::JoinSet::new();
        for (index, unit) in units.iter().enumerate() {
            if unit.load_state != "loaded" {
                continue;
            }
            let client = self.clone();
            let path = unit.unit_path.clone();
            tasks.spawn(async move {
                let result = async {
                    let triggers = client.unit_proxy(&path).await?.triggers().await?;
                    anyhow::Ok((triggers, client.unit_props(kind, &path).await?))
                }
                .await;
                (index, result)
            });
        }
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, Ok((triggers, props)))) => {
                    units[index].triggers = triggers;
                    units[index].props = Some(props);
                }
                Ok((index, Err(e))) => {
                    tracing::warn!(unit = %units[index].name, error = %format!("{e:#}"), "failed to read unit columns");
                }
                Err(e) => tracing::warn!(error = %e, "column task failed"),
            }
        }
    }

    async fn unit_proxy(&self, path: &str) -> Result<UnitProxy<'static>> {
        UnitProxy::builder(&self.connection)
            .path(path.to_string())?
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .context("failed to create Unit proxy")
    }

    /// Read the properties specific to `kind` from the unit at `path`.
    async fn unit_props(&self, kind: UnitKind, path: &str) -> Result<UnitProps> {
        match kind {
            UnitKind::Service => {
                let service = ServiceProxy::builder(&self.connection)
                    .path(path)?
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await
                    .context("failed to create Service proxy")?;
                Ok(UnitProps::Service {
                    main_pid: service.main_pid().await.unwrap_or(0),
                    memory_bytes: service
                        .memory_current()
                        .await
                        .ok()
                        .filter(|bytes| *bytes != u64::MAX),
                    exec_start: match service.exec_start().await.unwrap_or_default().first() {
                        Some((binary, args, ..)) if args.is_empty() => binary.clone(),
                        Some((_, args, ..)) => args.join(" "),
                        None => String::new(),
                    },
                })
            }
            UnitKind::Timer => {
                let timer = TimerProxy::builder(&self.connection)
                    .path(path)?
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await
                    .context("failed to create Timer proxy")?;
                let next = next_elapse(
                    timer.next_elapse_realtime().await?,
                    timer.next_elapse_monotonic().await?,
                    glib::real_time() as u64,
                    glib::monotonic_time() as u64,
                );
                Ok(UnitProps::Timer {
                    next,
                    last: timestamp(timer.last_trigger().await?),
                    schedule: format_schedule(
                        &timer.timers_calendar().await?,
                        &timer.timers_monotonic().await?,
                    ),
                    persistent: timer.persistent().await?,
                })
            }
            UnitKind::Socket => {
                let socket = SocketProxy::builder(&self.connection)
                    .path(path)?
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await
                    .context("failed to create Socket proxy")?;
                Ok(UnitProps::Socket {
                    listen: format_listen(&socket.listen().await?),
                    connections: socket.n_connections().await?,
                    accepted: socket.n_accepted().await?,
                    accept: socket.accept().await?,
                })
            }
            UnitKind::Path => {
                let proxy = PathProxy::builder(&self.connection)
                    .path(path)?
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await
                    .context("failed to create Path proxy")?;
                Ok(UnitProps::Path {
                    watches: format_watches(&proxy.paths().await?),
                })
            }
        }
    }

    /// Fetch detailed properties for a single unit.
    ///
    /// Uses `GetUnit` when loaded; otherwise `LoadUnit` so disabled/unloaded
    /// units still open in the detail panel.
    pub async fn get_unit_detail(&self, name: &str) -> Result<UnitDetail> {
        let kind = UnitKind::from_name(name)
            .with_context(|| format!("{name} is not a supported unit type"))?;
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;

        let path = load_path(&manager, name).await?;
        let unit = self.unit_proxy(&path).await?;

        let description = unit.description().await.unwrap_or_default();
        let active_state = unit
            .active_state()
            .await
            .unwrap_or_else(|_| "unknown".into());
        let sub_state = unit.sub_state().await.unwrap_or_else(|_| "unknown".into());
        let load_state = unit.load_state().await.unwrap_or_else(|_| "unknown".into());
        let fragment_path = unit.fragment_path().await.unwrap_or_default();
        let enabled_state = manager
            .get_unit_file_state(name)
            .await
            .unwrap_or_else(|_| "unknown".into());

        Ok(UnitDetail {
            scope: self.scope,
            name: name.to_string(),
            description,
            active_state,
            sub_state,
            load_state,
            can_reload: unit.can_reload().await.unwrap_or(true),
            triggers: unit.triggers().await.unwrap_or_default(),
            props: self.unit_props(kind, &path).await?,
            fragment_path,
            enabled_state,
            unit_path: path.to_string(),
        })
    }

    /// Where the unit's configuration comes from.
    pub async fn unit_sources(&self, name: &str) -> Result<UnitSources> {
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;
        let path = load_path(&manager, name).await?;
        let unit = self.unit_proxy(&path).await?;
        Ok(UnitSources {
            fragment: unit.fragment_path().await?,
            drop_ins: unit.drop_in_paths().await?,
            active: unit.active_state().await? == "active",
        })
    }

    /// Names of related units, for every relation the app looks at.
    pub async fn unit_relations(&self, name: &str) -> Result<RelationProperties> {
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;
        let path = load_path(&manager, name).await?;
        // One GetAll instead of a round trip per relation.
        let properties = zbus::fdo::PropertiesProxy::builder(&self.connection)
            .destination("org.freedesktop.systemd1")?
            .path(path)?
            .build()
            .await
            .context("failed to create Properties proxy")?
            .get_all(InterfaceName::try_from("org.freedesktop.systemd1.Unit")?.into())
            .await
            .with_context(|| format!("reading the relations of {name} failed"))?;
        properties
            .into_iter()
            .filter(|(property, _)| is_relation_property(property))
            .map(|(property, value)| Ok((property, Vec::<String>::try_from(value)?)))
            .collect()
    }

    /// ActiveState of every loaded unit, by name.
    pub async fn active_states(&self) -> Result<HashMap<String, String>> {
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;
        let units = manager.list_units().await.context("ListUnits failed")?;
        Ok(units.into_iter().map(|unit| (unit.0, unit.3)).collect())
    }

    /// `daemon-reload`, needed after unit files change.
    pub async fn reload_daemon(&self) -> Result<()> {
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;
        call_interactive::<()>(&manager, "Reload", &()).await
    }

    /// Perform a lifecycle or enable/disable action.
    ///
    /// # Polkit / interactive auth
    ///
    /// Every privileged systemd method below is invoked via [`call_interactive`]
    /// (`AllowInteractiveAuth`) so the session Polkit agent can show a password
    /// dialog when needed:
    ///
    /// | UI control              | `ServiceAction` | D-Bus method(s)                          |
    /// |-------------------------|-----------------|------------------------------------------|
    /// | Start button            | `Start`         | `StartUnit`                              |
    /// | Stop button             | `Stop`          | `StopUnit`                               |
    /// | Restart button          | `Restart`       | `RestartUnit`                            |
    /// | Reload button           | `Reload`        | `ReloadUnit`                             |
    /// | Enabled switch on       | `Enable`        | `EnableUnitFiles` + `Reload`             |
    /// | Enabled switch off      | `Disable`       | `DisableUnitFiles` + `Reload`            |
    ///
    /// The user manager normally needs no authorization; the flag is harmless there.
    /// Read-only UI (list, detail, logs/journal) does not need this flag.
    pub async fn perform_action(&self, name: &str, action: ServiceAction) -> Result<()> {
        let manager = ManagerProxy::new(&self.connection)
            .await
            .context("failed to create Manager proxy")?;

        const MODE: &str = "replace";

        match action {
            ServiceAction::Start => {
                call_interactive::<OwnedObjectPath>(&manager, "StartUnit", &(name, MODE))
                    .await
                    .with_context(|| format!("StartUnit({name}) failed"))?;
            }
            ServiceAction::Stop => {
                call_interactive::<OwnedObjectPath>(&manager, "StopUnit", &(name, MODE))
                    .await
                    .with_context(|| format!("StopUnit({name}) failed"))?;
            }
            ServiceAction::Restart => {
                call_interactive::<OwnedObjectPath>(&manager, "RestartUnit", &(name, MODE))
                    .await
                    .with_context(|| format!("RestartUnit({name}) failed"))?;
            }
            ServiceAction::Reload => {
                call_interactive::<OwnedObjectPath>(&manager, "ReloadUnit", &(name, MODE))
                    .await
                    .with_context(|| format!("ReloadUnit({name}) failed"))?;
            }
            ServiceAction::Enable => {
                // Permanent enable (survives reboot). force=true replaces conflicting symlinks.
                let files: &[&str] = &[name];
                call_interactive::<(bool, Vec<(String, String, String)>)>(
                    &manager,
                    "EnableUnitFiles",
                    &(files, false, true),
                )
                .await
                .with_context(|| format!("EnableUnitFiles({name}) failed"))?;
                // daemon-reload also requires auth on many systems.
                call_interactive::<()>(&manager, "Reload", &())
                    .await
                    .context("daemon-reload after enable failed")?;
            }
            ServiceAction::Disable => {
                // Runtime-enabled units live under /run and must be disabled with runtime=true.
                let state = manager.get_unit_file_state(name).await.unwrap_or_default();
                let runtime = matches!(
                    state.as_str(),
                    "enabled-runtime" | "linked-runtime" | "masked-runtime"
                );
                let files: &[&str] = &[name];
                call_interactive::<Vec<(String, String, String)>>(
                    &manager,
                    "DisableUnitFiles",
                    &(files, runtime),
                )
                .await
                .with_context(|| format!("DisableUnitFiles({name}, runtime={runtime}) failed"))?;
                call_interactive::<()>(&manager, "Reload", &())
                    .await
                    .context("daemon-reload after disable failed")?;
            }
        }

        Ok(())
    }
}

/// Object path of a unit, loading it first if it is not in memory.
async fn load_path(manager: &ManagerProxy<'_>, name: &str) -> Result<OwnedObjectPath> {
    match manager.get_unit(name).await {
        Ok(path) => Ok(path),
        Err(_) => manager
            .load_unit(name)
            .await
            .with_context(|| format!("LoadUnit({name}) failed (unit not loaded)")),
    }
}

/// Merge installed unit files with loaded units into one row per unit of `kind`.
fn merge_units(
    scope: UnitScope,
    kind: UnitKind,
    unit_files: Vec<(String, String)>,
    units: Vec<UnitTuple>,
) -> Vec<UnitSummary> {
    let mut by_name: HashMap<String, UnitSummary> = HashMap::new();

    let template_suffix = format!("@.{}", kind.suffix());

    // 1) All installed unit files (includes disabled / not loaded).
    for (path, enabled_state) in unit_files {
        let Some(name) = path.rsplit('/').next().map(str::to_string) else {
            continue;
        };
        if UnitKind::from_name(&name) != Some(kind) {
            continue;
        }
        // Template definitions (foo@.service), not concrete instances.
        if name.ends_with(&template_suffix) {
            continue;
        }
        let category = classify_unit(&path, &name, scope, enabled_state.as_str());
        by_name.insert(
            name.clone(),
            UnitSummary {
                scope,
                name,
                description: String::new(),
                load_state: "not-found".into(),
                active_state: "inactive".into(),
                sub_state: "dead".into(),
                unit_path: String::new(),
                enabled_state,
                unit_file_path: path,
                category,
                triggers: Vec::new(),
                props: None,
            },
        );
    }

    // 2) Overlay live state from loaded units (running, failed, recently used, …).
    for (name, description, load_state, active_state, sub_state, _following, unit_path, ..) in units
    {
        if UnitKind::from_name(&name) != Some(kind) {
            continue;
        }

        let existing = by_name.get(&name);
        let enabled_state = existing
            .map(|s| s.enabled_state.clone())
            .unwrap_or_else(|| "unknown".into());
        let unit_file_path = existing
            .map(|s| s.unit_file_path.clone())
            .unwrap_or_default();
        let category = classify_unit(&unit_file_path, &name, scope, enabled_state.as_str());

        by_name.insert(
            name.clone(),
            UnitSummary {
                scope,
                name,
                description,
                load_state,
                active_state,
                sub_state,
                unit_path: unit_path.to_string(),
                enabled_state,
                unit_file_path,
                category,
                triggers: Vec::new(),
                props: None,
            },
        );
    }

    // Prefer a clearer load_state label for unit-file-only rows; reclassify if needed.
    for summary in by_name.values_mut() {
        if summary.unit_path.is_empty() && summary.load_state == "not-found" {
            summary.load_state = "unloaded".into();
        }
        summary.category = classify_unit(
            &summary.unit_file_path,
            &summary.name,
            scope,
            summary.enabled_state.as_str(),
        );
    }

    let mut services: Vec<UnitSummary> = by_name.into_values().collect();
    services.sort_by_key(|a| a.name.to_lowercase());
    services
}

/// Schedule lines in unit-file terms, e.g. `OnCalendar=daily`, `OnBootSec=15m 0s`.
fn format_schedule(
    calendar: &[(String, String, u64)],
    monotonic: &[(String, u64, u64)],
) -> Vec<String> {
    let calendar = calendar
        .iter()
        .map(|(base, spec, _)| format!("{base}={spec}"));
    let monotonic = monotonic.iter().map(|(base, usec, _)| {
        let base = base.replace("USec", "Sec");
        format!("{base}={}", format_duration(usec / 1_000_000))
    });
    calendar.chain(monotonic).collect()
}

fn format_listen(listen: &[(String, String)]) -> Vec<String> {
    listen
        .iter()
        .map(|(kind, address)| format!("{address} ({kind})"))
        .collect()
}

fn format_watches(paths: &[(String, String)]) -> Vec<String> {
    paths
        .iter()
        .map(|(condition, path)| format!("{condition}={path}"))
        .collect()
}

/// Call a Manager method with interactive Polkit authorization allowed.
///
/// Without `AllowInteractiveAuth`, privileged calls fail immediately with
/// `org.freedesktop.DBus.Error.InteractiveAuthorizationRequired` and no
/// password dialog is shown.
async fn call_interactive<R>(
    manager: &ManagerProxy<'_>,
    method: &str,
    body: &(impl serde::Serialize + DynamicType),
) -> Result<R>
where
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    manager
        .inner()
        .call_with_flags::<_, _, R>(method, MethodFlags::AllowInteractiveAuth.into(), body)
        .await
        .with_context(|| format!("D-Bus {method} call failed"))?
        .with_context(|| format!("D-Bus {method} returned no reply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UnitCategory;

    fn loaded(name: &str) -> UnitTuple {
        let path = OwnedObjectPath::try_from("/org/freedesktop/systemd1/unit/x").unwrap();
        (
            name.into(),
            "Description".into(),
            "loaded".into(),
            "active".into(),
            "running".into(),
            String::new(),
            path.clone(),
            0,
            String::new(),
            path,
        )
    }

    fn file(path: &str) -> (String, String) {
        (path.into(), "enabled".into())
    }

    #[test]
    fn merges_live_state_onto_unit_files() {
        let merged = merge_units(
            UnitScope::System,
            UnitKind::Service,
            vec![
                file("/usr/lib/systemd/system/nginx.service"),
                file("/usr/lib/systemd/system/apache2.service"),
            ],
            vec![loaded("nginx.service")],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "apache2.service");
        assert_eq!(merged[0].load_state, "unloaded");
        assert_eq!(merged[0].active_state, "inactive");
        assert_eq!(merged[1].active_state, "active");
        assert_eq!(merged[1].enabled_state, "enabled");
        assert_eq!(
            merged[1].unit_file_path,
            "/usr/lib/systemd/system/nginx.service"
        );
    }

    #[test]
    fn skips_templates_and_other_unit_types() {
        let merged = merge_units(
            UnitScope::System,
            UnitKind::Service,
            vec![
                file("/usr/lib/systemd/system/getty@.service"),
                file("/usr/lib/systemd/system/dbus.socket"),
            ],
            vec![loaded("dbus.socket"), loaded("getty@tty1.service")],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "getty@tty1.service");
    }

    #[test]
    fn lists_only_the_requested_kind() {
        let merged = merge_units(
            UnitScope::System,
            UnitKind::Timer,
            vec![
                file("/usr/lib/systemd/system/backup.service"),
                file("/usr/lib/systemd/system/backup.timer"),
                file("/usr/lib/systemd/system/backup@.timer"),
            ],
            vec![loaded("backup.service"), loaded("backup@home.timer")],
        );
        let names: Vec<&str> = merged.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["backup.timer", "backup@home.timer"]);
    }

    #[test]
    fn formats_activation_properties() {
        assert_eq!(
            format_schedule(
                &[("OnCalendar".into(), "daily".into(), 0)],
                &[("OnBootUSec".into(), 900_000_000, 0)]
            ),
            ["OnCalendar=daily", "OnBootSec=15m 0s"]
        );
        assert_eq!(
            format_listen(&[("Stream".into(), "/run/a.sock".into())]),
            ["/run/a.sock (Stream)"]
        );
        assert_eq!(
            format_watches(&[("PathExists".into(), "/tmp/x".into())]),
            ["PathExists=/tmp/x"]
        );
    }

    #[test]
    fn user_units_carry_user_scope_and_category() {
        let merged = merge_units(
            UnitScope::User,
            UnitKind::Service,
            vec![
                file("/usr/lib/systemd/user/dbus.service"),
                file("/run/user/1000/systemd/generator.late/app-x@autostart.service"),
            ],
            vec![loaded("dbus.service")],
        );
        assert_eq!(merged.len(), 2);
        for unit in merged {
            assert_eq!(unit.scope, UnitScope::User);
            assert_eq!(unit.category, UnitCategory::User);
        }
    }
}
