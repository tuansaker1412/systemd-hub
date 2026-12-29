//! Units whose interruption can end the session or cut off the machine.

use crate::models::{ServiceAction, UnitKind};

/// Whether `action` on `name` should be confirmed first.
pub fn needs_confirmation(name: &str, action: ServiceAction) -> bool {
    let disruptive = matches!(
        action,
        ServiceAction::Stop | ServiceAction::Restart | ServiceAction::Disable
    );
    disruptive && is_critical_unit(name)
}

fn is_critical_unit(name: &str) -> bool {
    let base = match UnitKind::from_name(name) {
        Some(kind) => &name[..name.len() - kind.suffix().len() - 1],
        None => name,
    };
    let stem = base.split('@').next().unwrap_or(base).to_ascii_lowercase();

    // `dbus-org.*` are aliases of logind, NetworkManager, resolved and similar.
    if ["dbus-org.", "systemd-journald", "systemd-udevd"]
        .iter()
        .any(|prefix| stem.starts_with(prefix))
    {
        return true;
    }
    matches!(
        stem.as_str(),
        "dbus"
            | "dbus-broker"
            | "polkit"
            | "systemd-logind"
            | "user"
            // Display managers and desktop shells
            | "display-manager"
            | "gdm"
            | "gdm3"
            | "sddm"
            | "lightdm"
            | "greetd"
            | "org.gnome.shell"
            | "plasma-kwin_wayland"
            | "plasma-kwin_x11"
            // Network and remote access
            | "networkmanager"
            | "systemd-networkd"
            | "systemd-resolved"
            | "wpa_supplicant"
            | "iwd"
            | "ssh"
            | "sshd"
            // Audio
            | "pipewire"
            | "pipewire-pulse"
            | "wireplumber"
            | "pulseaudio"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_units_match_across_kinds_and_instances() {
        for name in [
            "dbus.service",
            "dbus.socket",
            "NetworkManager.service",
            "user@1000.service",
            "org.gnome.Shell@wayland.service",
            "dbus-org.freedesktop.login1.service",
            "systemd-journald-dev-log.socket",
        ] {
            assert!(is_critical_unit(name), "{name}");
        }
        for name in ["nginx.service", "ssh-agent.service", "userdbd.service"] {
            assert!(!is_critical_unit(name), "{name}");
        }
    }

    #[test]
    fn only_disruptive_actions_are_confirmed() {
        use ServiceAction::*;
        for action in [Stop, Restart, Disable] {
            assert!(needs_confirmation("dbus.service", action));
            assert!(!needs_confirmation("nginx.service", action));
        }
        for action in [Start, Reload, Enable] {
            assert!(!needs_confirmation("dbus.service", action));
        }
    }
}
