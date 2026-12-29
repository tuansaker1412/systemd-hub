//! Read, check and edit unit files.
//!
//! Vendor files are never modified. A unit the user or admin wrote themselves is
//! edited in place; everything else gets a drop-in, like `systemctl edit`.
//! System files are written through `pkexec`, so Polkit authorizes every write.

use anyhow::{bail, ensure, Context, Result};
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::models::{UnitId, UnitKind, UnitScope};

const SYSTEM_CONFIG_DIR: &str = "/etc/systemd/system";
const OVERRIDE_NAME: &str = "override.conf";
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20);

/// One file that makes up a unit's configuration.
#[derive(Debug, Clone)]
pub struct UnitFile {
    pub path: PathBuf,
    /// Contents, or why they could not be read.
    pub content: std::result::Result<String, String>,
}

/// The file an edit goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditTarget {
    pub path: PathBuf,
    /// Contents when loaded; `None` if the file does not exist yet.
    pub original: Option<String>,
    /// True for `override.conf`, false for the unit's own file.
    pub is_override: bool,
}

/// A unit's files as loaded, main file first.
#[derive(Debug, Clone)]
pub struct UnitFiles {
    pub id: UnitId,
    pub files: Vec<UnitFile>,
    /// Where edits go, or why this unit is read-only.
    pub target: std::result::Result<EditTarget, String>,
    pub active: bool,
}

/// Load the main file, the drop-ins and the edit target of a unit.
pub fn load(id: &UnitId, fragment: &str, drop_ins: &[String], active: bool) -> UnitFiles {
    let files = std::iter::once(fragment)
        .chain(drop_ins.iter().map(String::as_str))
        .filter(|path| !path.is_empty())
        .map(|path| UnitFile {
            path: path.into(),
            content: fs::read_to_string(path).map_err(|e| e.to_string()),
        })
        .collect();
    let target = config_dir(id.scope)
        .map_err(|e| e.to_string())
        .and_then(|dir| edit_target(id, fragment, &dir));
    UnitFiles {
        id: id.clone(),
        files,
        target,
        active,
    }
}

fn config_dir(scope: UnitScope) -> Result<PathBuf> {
    match scope {
        UnitScope::System => Ok(SYSTEM_CONFIG_DIR.into()),
        UnitScope::User => {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")))
                .context("neither XDG_CONFIG_HOME nor HOME is set")?;
            Ok(base.join("systemd/user"))
        }
    }
}

/// Names become path components of privileged writes, so accept only what
/// systemd itself allows in unit names.
fn is_valid_unit_name(name: &str) -> bool {
    name.len() < 256
        && !name.starts_with(['.', '-'])
        && UnitKind::from_name(name).is_some()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ":-_.\\@".contains(c))
}

fn edit_target(
    id: &UnitId,
    fragment: &str,
    config_dir: &Path,
) -> std::result::Result<EditTarget, String> {
    if !is_valid_unit_name(&id.name) {
        return Err("Unsupported unit name".into());
    }
    if fragment.is_empty() {
        return Err("This unit has no unit file".into());
    }
    // Masking links the unit file to /dev/null.
    if fs::canonicalize(fragment).is_ok_and(|path| path == Path::new("/dev/null")) {
        return Err("This unit is masked".into());
    }
    if fragment.starts_with("/run/") {
        return Err("Generated and temporary units are read-only".into());
    }

    let own_file = config_dir.join(&id.name);
    let is_override = Path::new(fragment) != own_file || is_symlink(&own_file);
    let path = if is_override {
        config_dir
            .join(format!("{}.d", id.name))
            .join(OVERRIDE_NAME)
    } else {
        own_file
    };
    reject_symlinks(&path, is_override).map_err(|e| e.to_string())?;
    let original =
        read_optional(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    Ok(EditTarget {
        path,
        original,
        is_override,
    })
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink())
}

/// Refuse to write through a symlinked file or drop-in directory.
fn reject_symlinks(path: &Path, is_override: bool) -> Result<()> {
    let drop_in_dir = path.parent().filter(|_| is_override);
    for candidate in drop_in_dir.into_iter().chain([path]) {
        ensure!(
            !is_symlink(candidate),
            "{} is a symbolic link",
            candidate.display()
        );
    }
    Ok(())
}

fn read_optional(path: &Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Fail if the target is no longer what the user started editing.
fn ensure_unchanged(target: &EditTarget) -> Result<()> {
    reject_symlinks(&target.path, target.is_override)?;
    let current = read_optional(&target.path)
        .with_context(|| format!("cannot read {}", target.path.display()))?;
    ensure!(
        current == target.original,
        "{} was changed by another program; reload it before saving",
        target.path.display()
    );
    Ok(())
}

/// Problems `systemd-analyze verify` finds with `content` that the unit does not
/// already have. The check runs on a temporary copy; nothing is installed.
pub async fn check(files: &UnitFiles, content: &str) -> Vec<String> {
    let (before, after) = tokio::join!(verify(files, None), verify(files, Some(content)));
    match after {
        Ok(after) => {
            let before = before.unwrap_or_default();
            after.into_iter().filter(|l| !before.contains(l)).collect()
        }
        Err(e) => vec![format!("The syntax check could not run: {e:#}")],
    }
}

/// Verify a copy of the unit, with the edit target replaced by `content` if given.
async fn verify(files: &UnitFiles, content: Option<&str>) -> Result<Vec<String>> {
    let dir = tempfile::tempdir().context("cannot create a temporary directory")?;
    let copy = write_copy(files, content, dir.path())?;

    let mut command = verify_command(files.id.scope, &copy, dir.path())?;
    let output = tokio::time::timeout(VERIFY_TIMEOUT, command.output())
        .await
        .context("systemd-analyze timed out")?
        .context("failed to run systemd-analyze")?;

    let prefix = format!("{}/", dir.path().display());
    let lines: Vec<String> = String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(|line| line.trim().replace(&prefix, ""))
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() && !output.status.success() {
        bail!("systemd-analyze failed ({})", output.status);
    }
    Ok(lines)
}

fn verify_command(scope: UnitScope, unit: &Path, dir: &Path) -> Result<Command> {
    let mut command = Command::new("systemd-analyze");
    command.args(["verify", "--man=no", "--recursive-errors=no"]);
    if scope == UnitScope::User {
        // `verify --user` replaces $XDG_RUNTIME_DIR/systemd/private, the socket of
        // the running user manager. A private runtime dir keeps it away from there.
        let runtime_dir = dir.join("runtime");
        fs::create_dir(&runtime_dir)?;
        command.arg("--user").env("XDG_RUNTIME_DIR", runtime_dir);
    }
    command
        .arg(unit)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    Ok(command)
}

/// Lay the unit out in `dir` the way systemd would load it; returns the main file.
fn write_copy(files: &UnitFiles, content: Option<&str>, dir: &Path) -> Result<PathBuf> {
    let main = dir.join(&files.id.name);
    let drop_in_dir = dir.join(format!("{}.d", files.id.name));
    fs::create_dir(&drop_in_dir)?;
    for (index, file) in files.files.iter().enumerate() {
        let destination = if index == 0 {
            main.clone()
        } else {
            drop_in_dir.join(file.path.file_name().context("drop-in without a name")?)
        };
        let text = file
            .content
            .as_ref()
            .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", file.path.display()))?;
        fs::write(destination, text)?;
    }
    if let (Some(content), Ok(target)) = (content, &files.target) {
        let destination = if target.is_override {
            drop_in_dir.join(OVERRIDE_NAME)
        } else {
            main.clone()
        };
        fs::write(destination, content)?;
    }
    Ok(main)
}

/// Write `content` to the edit target. The caller reloads the manager afterwards.
pub async fn write(scope: UnitScope, target: &EditTarget, content: &str) -> Result<()> {
    ensure_unchanged(target)?;
    let mut content = content.to_string();
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    let mode = fs::metadata(&target.path)
        .map(|meta| meta.permissions().mode() & 0o777)
        .unwrap_or(0o644);
    match scope {
        UnitScope::User => write_atomically(&target.path, &content, mode),
        UnitScope::System => {
            let mode = format!("{mode:o}");
            let args = ["/usr/bin/install", "-D", "-m", &mode, "-T", "/dev/stdin"];
            run_privileged(&args, &target.path, &content).await
        }
    }
}

/// Delete the drop-in. Never deletes a unit's own file.
pub async fn remove_override(scope: UnitScope, target: &EditTarget) -> Result<()> {
    ensure!(target.is_override, "only drop-ins can be removed");
    ensure_unchanged(target)?;
    match scope {
        UnitScope::User => {
            fs::remove_file(&target.path)
                .with_context(|| format!("cannot delete {}", target.path.display()))?;
            // Succeeds only when no other drop-in is left.
            if let Some(dir) = target.path.parent() {
                let _ = fs::remove_dir(dir);
            }
            Ok(())
        }
        UnitScope::System => run_privileged(&["/usr/bin/rm", "--"], &target.path, "").await,
    }
}

fn write_atomically(path: &Path, content: &str, mode: u32) -> Result<()> {
    let dir = path.parent().context("target has no directory")?;
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("cannot write in {}", dir.display()))?;
    file.write_all(content.as_bytes())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    file.as_file().sync_all()?;
    file.persist(path)
        .with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

/// Run `args path` as root through Polkit, without a shell.
async fn run_privileged(args: &[&str], path: &Path, stdin: &str) -> Result<()> {
    let mut child = Command::new("pkexec")
        .args(args)
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to run pkexec")?;
    let mut pipe = child.stdin.take().context("pkexec has no stdin")?;
    // A refused authorization closes the pipe early; the exit status explains it.
    let _ = pipe.write_all(stdin.as_bytes()).await;
    drop(pipe);
    let output = child
        .wait_with_output()
        .await
        .context("failed to wait for pkexec")?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(126) => bail!("authentication was cancelled"),
        Some(127) => bail!("not authorized"),
        _ => bail!(
            "{} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn user(name: &str) -> UnitId {
        UnitId {
            scope: UnitScope::User,
            name: name.into(),
        }
    }

    #[test]
    fn vendor_units_are_edited_through_a_drop_in() {
        let dir = tempfile::tempdir().unwrap();
        let target = edit_target(
            &user("a.service"),
            "/usr/lib/systemd/user/a.service",
            dir.path(),
        )
        .unwrap();
        assert_eq!(target.path, dir.path().join("a.service.d/override.conf"));
        assert!(target.is_override);
        assert_eq!(target.original, None);
    }

    #[test]
    fn own_units_are_edited_in_place_but_linked_ones_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("a.service");
        fs::write(&own, "[Service]\n").unwrap();
        let target = edit_target(&user("a.service"), own.to_str().unwrap(), dir.path()).unwrap();
        assert_eq!(target.path, own);
        assert!(!target.is_override);
        assert_eq!(target.original.as_deref(), Some("[Service]\n"));

        let linked = dir.path().join("b.service");
        symlink(&own, &linked).unwrap();
        let target = edit_target(&user("b.service"), linked.to_str().unwrap(), dir.path()).unwrap();
        assert!(target.is_override);
    }

    #[test]
    fn unsafe_names_and_uneditable_units_are_refused() {
        let dir = Path::new("/nonexistent");
        for name in [
            "../x.service",
            "a b.service",
            ".x.service",
            "-x.service",
            "x.mount",
        ] {
            assert!(
                edit_target(&user(name), "/usr/lib/x", dir).is_err(),
                "{name}"
            );
        }
        for fragment in [
            "",
            "/dev/null",
            "/run/user/1000/systemd/generator.late/a.service",
        ] {
            assert!(edit_target(&user("a.service"), fragment, dir).is_err());
        }
        assert!(is_valid_unit_name("dev-disk\\x2dby@1:0.service"));
    }

    #[test]
    fn masked_units_are_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("a.service");
        symlink("/dev/null", &own).unwrap();
        let error = edit_target(&user("a.service"), own.to_str().unwrap(), dir.path()).unwrap_err();
        assert!(error.contains("masked"), "{error}");
    }

    #[test]
    fn symlinked_drop_ins_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        symlink(elsewhere.path(), dir.path().join("a.service.d")).unwrap();
        let error = edit_target(&user("a.service"), "/usr/lib/a.service", dir.path()).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
    }

    #[tokio::test]
    async fn writes_and_removes_a_user_drop_in() {
        let dir = tempfile::tempdir().unwrap();
        let load = || edit_target(&user("a.service"), "/usr/lib/a.service", dir.path()).unwrap();

        write(UnitScope::User, &load(), "[Service]\nNice=5")
            .await
            .unwrap();
        let target = load();
        assert_eq!(target.original.as_deref(), Some("[Service]\nNice=5\n"));
        let mode = fs::metadata(&target.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);

        remove_override(UnitScope::User, &target).await.unwrap();
        assert!(!dir.path().join("a.service.d").exists());
    }

    #[tokio::test]
    async fn refuses_to_overwrite_outside_changes() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("a.service");
        fs::write(&own, "one\n").unwrap();
        let target = edit_target(&user("a.service"), own.to_str().unwrap(), dir.path()).unwrap();
        fs::write(&own, "two\n").unwrap();

        let error = write(UnitScope::User, &target, "three\n")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("changed by another program"));
        assert_eq!(fs::read_to_string(&own).unwrap(), "two\n");
        assert!(remove_override(UnitScope::User, &target).await.is_err());
        assert!(own.exists());
    }

    #[test]
    fn user_verification_stays_out_of_the_real_runtime_dir() {
        let dir = tempfile::tempdir().unwrap();
        let unit = dir.path().join("a.service");
        let command = verify_command(UnitScope::User, &unit, dir.path()).unwrap();
        let runtime_dir = command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == "XDG_RUNTIME_DIR")
            .and_then(|(_, value)| value)
            .expect("XDG_RUNTIME_DIR is overridden");
        assert!(Path::new(runtime_dir).starts_with(dir.path()));
    }

    #[test]
    fn verification_copy_contains_the_edit() {
        let dir = tempfile::tempdir().unwrap();
        let files = UnitFiles {
            id: user("a.service"),
            files: vec![UnitFile {
                path: "/usr/lib/a.service".into(),
                content: Ok("main".into()),
            }],
            target: Ok(EditTarget {
                path: "/x/a.service.d/override.conf".into(),
                original: None,
                is_override: true,
            }),
            active: false,
        };
        let main = write_copy(&files, Some("edit"), dir.path()).unwrap();
        assert_eq!(fs::read_to_string(main).unwrap(), "main");
        let drop_in = dir.path().join("a.service.d/override.conf");
        assert_eq!(fs::read_to_string(drop_in).unwrap(), "edit");
    }
}
