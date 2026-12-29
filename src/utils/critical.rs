//! Units whose interruption can end the session or cut off the machine.

use crate::models::{ServiceAction, UnitKind};

/// Affected units named in the question before the rest is only counted.
const MAX_LISTED: usize = 10;

/// What to warn about before `action` on `name`, or `None` if it can just run.
/// `affected` are the running units that stop or restart along with it.
pub fn confirmation_text(name: &str, action: ServiceAction, affected: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    if is_critical_action(name, action) {
        parts.push(
            "This unit is important to your session or system. \
             You could lose your desktop, network, sound or remote access."
                .to_string(),
        );
    }
    if !affected.is_empty() {
        let effect = match action {
            ServiceAction::Restart => "restart",
            _ => "stop",
        };
        let mut lines = vec![format!("These running units will also {effect}:")];
        lines.extend(affected.iter().take(MAX_LISTED).cloned());
        if affected.len() > MAX_LISTED {
            lines.push(format!("and {} more", affected.len() - MAX_LISTED));
        }
        parts.push(lines.join("\n"));
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn is_critical_action(name: &str, action: ServiceAction) -> bool {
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
    fn affected_units_are_named_and_the_rest_counted() {
        use ServiceAction::*;
        assert_eq!(confirmation_text("nginx.service", Stop, &[]), None);

        let one = ["php.service".to_string()];
        let text = confirmation_text("nginx.service", Stop, &one).unwrap();
        assert_eq!(text, "These running units will also stop:\nphp.service");
        let text = confirmation_text("nginx.service", Restart, &one).unwrap();
        assert!(text.contains("also restart"));
        let text = confirmation_text("dbus.service", Stop, &one).unwrap();
        assert!(text.contains("important") && text.contains("php.service"));

        let many: Vec<String> = (0..14).map(|i| format!("{i}.service")).collect();
        let text = confirmation_text("nginx.service", Stop, &many).unwrap();
        assert!(text.ends_with("and 4 more"));
    }

    #[test]
    fn only_disruptive_actions_are_confirmed() {
        use ServiceAction::*;
        for action in [Stop, Restart, Disable] {
            assert!(is_critical_action("dbus.service", action));
            assert!(!is_critical_action("nginx.service", action));
        }
        for action in [Start, Reload, Enable] {
            assert!(!is_critical_action("dbus.service", action));
        }
    }
}
