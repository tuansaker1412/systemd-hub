//! Unit listing, detail, and lifecycle actions via the D-Bus layer.

use anyhow::{bail, Context, Result};
use std::sync::Arc;
use tokio::sync::Mutex;

use super::unit_files::{self, EditTarget, UnitFiles};
use crate::dbus::SystemdClient;
use crate::models::{
    DependencyMap, ServiceAction, StopWalk, UnitDetail, UnitId, UnitKind, UnitScope, UnitSummary,
};

type ClientSlot = Arc<Mutex<Option<SystemdClient>>>;

/// Units of one kind from every reachable manager.
#[derive(Debug)]
pub struct UnitListing {
    pub units: Vec<UnitSummary>,
    /// Set when one manager could not be listed; `units` then holds the other's.
    pub warning: Option<String>,
}

/// Service-layer façade for systemd unit operations.
///
/// Holds one shared D-Bus client per scope. Methods are async and must not be
/// awaited on the GTK main thread without offloading.
#[derive(Clone, Default)]
pub struct UnitService {
    system: ClientSlot,
    user: ClientSlot,
}

impl UnitService {
    pub fn new() -> Self {
        Self::default()
    }

    /// Connected client for `scope`, cloned out so the lock is not held during
    /// calls: an action waiting on a Polkit dialog must not block other requests.
    async fn client(&self, scope: UnitScope) -> Result<SystemdClient> {
        let slot = match scope {
            UnitScope::System => &self.system,
            UnitScope::User => &self.user,
        };
        let mut guard = slot.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(client.clone());
        }
        let client = SystemdClient::connect(scope).await?;
        *guard = Some(client.clone());
        Ok(client)
    }

    async fn list_scope(&self, scope: UnitScope, kind: UnitKind) -> Result<Vec<UnitSummary>> {
        self.client(scope).await?.list_units(kind).await
    }

    /// List system and user units of `kind`. Fails only when both managers fail.
    pub async fn list_units(&self, kind: UnitKind) -> Result<UnitListing> {
        let (system, user) = tokio::join!(
            self.list_scope(UnitScope::System, kind),
            self.list_scope(UnitScope::User, kind)
        );
        combine_listings(system, user)
    }

    pub async fn get_detail(&self, unit: &UnitId) -> Result<UnitDetail> {
        let client = self.client(unit.scope).await?;
        client.get_unit_detail(&unit.name).await
    }

    pub async fn perform_action(&self, unit: &UnitId, action: ServiceAction) -> Result<()> {
        let client = self.client(unit.scope).await?;
        client.perform_action(&unit.name, action).await
    }

    /// Units directly related to `unit`, with their current state.
    pub async fn dependencies(&self, unit: &UnitId) -> Result<DependencyMap> {
        let client = self.client(unit.scope).await?;
        let relations = client.unit_relations(&unit.name).await?;
        // Read after the relations: that may have loaded the unit.
        let states = client.active_states().await?;
        Ok(DependencyMap::new(unit.clone(), &relations, &states))
    }

    /// Running units that systemd stops or restarts along with `unit`.
    pub async fn stop_impact(&self, unit: &UnitId) -> Result<Vec<String>> {
        let client = self.client(unit.scope).await?;
        let mut walk = StopWalk::new(&unit.name);
        while let Some(name) = walk.next_unit() {
            walk.expand(&client.unit_relations(&name).await?);
        }
        let states = client.active_states().await?;
        Ok(walk.running(&unit.name, &states))
    }

    /// Read the unit's file, its drop-ins and where edits would go.
    pub async fn load_files(&self, unit: &UnitId) -> Result<UnitFiles> {
        let client = self.client(unit.scope).await?;
        let sources = client.unit_sources(&unit.name).await?;
        let unit = unit.clone();
        tokio::task::spawn_blocking(move || {
            unit_files::load(&unit, &sources.fragment, &sources.drop_ins, sources.active)
        })
        .await
        .context("reading unit files failed")
    }

    /// New problems `content` would introduce; empty when it looks fine.
    pub async fn check_file(&self, files: &UnitFiles, content: &str) -> Vec<String> {
        unit_files::check(files, content).await
    }

    /// Write the edited file, then make the manager reload its configuration.
    ///
    /// `Ok(Some(warning))` means the file was written but the reload failed.
    pub async fn save_file(
        &self,
        unit: &UnitId,
        target: &EditTarget,
        text: &str,
    ) -> Result<Option<String>> {
        unit_files::write(unit.scope, target, text).await?;
        Ok(self.reload_after_write(unit.scope).await)
    }

    /// Delete the unit's `override.conf`, then reload the manager.
    pub async fn remove_override(
        &self,
        unit: &UnitId,
        target: &EditTarget,
    ) -> Result<Option<String>> {
        unit_files::remove_override(unit.scope, target).await?;
        Ok(self.reload_after_write(unit.scope).await)
    }

    async fn reload_after_write(&self, scope: UnitScope) -> Option<String> {
        let reload = async { self.client(scope).await?.reload_daemon().await };
        let error = reload.await.err()?;
        Some(format!(
            "systemd did not reload its configuration: {error:#}"
        ))
    }
}

fn combine_listings(
    system: Result<Vec<UnitSummary>>,
    user: Result<Vec<UnitSummary>>,
) -> Result<UnitListing> {
    let (mut units, warning) = match (system, user) {
        (Ok(mut system), Ok(user)) => {
            system.extend(user);
            (system, None)
        }
        (Ok(system), Err(e)) => (system, Some(format!("User units unavailable: {e:#}"))),
        (Err(e), Ok(user)) => (user, Some(format!("System units unavailable: {e:#}"))),
        (Err(system), Err(user)) => bail!("system: {system:#}; user: {user:#}"),
    };
    units.sort_by_cached_key(|u| (u.name.to_lowercase(), u.scope));
    Ok(UnitListing { units, warning })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UnitCategory;
    use anyhow::anyhow;

    fn unit(scope: UnitScope, name: &str) -> UnitSummary {
        UnitSummary {
            scope,
            name: name.into(),
            description: String::new(),
            load_state: "loaded".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            unit_path: String::new(),
            enabled_state: "enabled".into(),
            unit_file_path: String::new(),
            category: UnitCategory::System,
            triggers: Vec::new(),
            props: None,
        }
    }

    #[test]
    fn keeps_same_named_units_from_both_scopes() {
        let listing = combine_listings(
            Ok(vec![unit(UnitScope::System, "dbus.service")]),
            Ok(vec![
                unit(UnitScope::User, "dbus.service"),
                unit(UnitScope::User, "a.service"),
            ]),
        )
        .unwrap();
        let ids: Vec<String> = listing.units.iter().map(|u| u.id().to_string()).collect();
        assert_eq!(
            ids,
            ["a.service (user)", "dbus.service", "dbus.service (user)"]
        );
        assert!(listing.warning.is_none());
    }

    #[test]
    fn one_failed_scope_still_lists_the_other() {
        let listing = combine_listings(
            Ok(vec![unit(UnitScope::System, "dbus.service")]),
            Err(anyhow!("no session bus")),
        )
        .unwrap();
        assert_eq!(listing.units.len(), 1);
        assert!(listing.warning.unwrap().contains("no session bus"));

        let listing = combine_listings(
            Err(anyhow!("no system bus")),
            Ok(vec![unit(UnitScope::User, "dbus.service")]),
        )
        .unwrap();
        assert_eq!(listing.units.len(), 1);
        assert!(listing.warning.unwrap().contains("no system bus"));
    }

    #[test]
    fn fails_when_both_scopes_fail() {
        let err = combine_listings(Err(anyhow!("one")), Err(anyhow!("two"))).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("one") && text.contains("two"));
    }
}
