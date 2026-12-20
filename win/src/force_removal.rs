//! Limited recovery for a broken per-user desktop uninstaller. Never invokes
//! its uninstall command and never permanently deletes application files.
use crate::core::{self, AppEntry, AppKind};
use std::{
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use winreg::{RegKey, RegValue, enums::*};

const PARENT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const REG_PARENT: &str = r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

#[derive(PartialEq)]
struct Snapshot {
    values: Vec<(String, RegValue)>,
    last_write: (u32, u32),
}

pub(crate) struct Plan {
    pub(crate) folder: PathBuf,
    pub(crate) registration: String,
    app: AppEntry,
    key_name: String,
    view: u32,
    written: Snapshot,
    folder_created: u64,
}

pub(crate) struct Outcome {
    pub(crate) recovery_dir: PathBuf,
}

pub(crate) fn preview(selected: &AppEntry) -> Result<Plan, String> {
    let (key_name, view) = target(selected).ok_or_else(|| {
        tr!(
            "只支持可确认的当前用户桌面卸载项。",
            "Only verifiable current-user desktop entries are supported."
        )
        .to_owned()
    })?;
    let apps = crate::windows::desktop_inventory_for_recovery().map_err(|error| {
        trf!(
            "安装记录读取不完整：{}",
            "Desktop app inventory is incomplete: {}",
            error
        )
    })?;
    let current = apps
        .iter()
        .find(|entry| entry.id == selected.id)
        .filter(|entry| same_app(entry, selected))
        .ok_or_else(|| {
            tr!(
                "安装记录已变化或读取不完整，请刷新后再试。",
                "The app changed or its inventory is incomplete. Refresh and try again."
            )
            .to_owned()
        })?;
    let folder = core::leftover_preview(current)
        .into_iter()
        .next()
        .ok_or_else(|| {
            tr!(
                "找不到归属明确的用户级独立安装目录。",
                "No attributable dedicated per-user installation folder was found."
            )
            .to_owned()
        })?;
    if apps
        .iter()
        .filter(|entry| entry.id != current.id)
        .any(|entry| {
            entry.install_location.as_ref().is_some_and(|path| {
                current
                    .install_location
                    .as_ref()
                    .is_some_and(|raw| overlaps(raw, path))
                    || (crate::windows::local_dos_path(path)
                        && crate::windows::real_directory(path)
                        && fs::canonicalize(path)
                            .ok()
                            .is_some_and(|path| overlaps(&folder, &path)))
            })
        })
    {
        return Err(tr!(
            "另一个应用也使用这个目录；未进行任何更改。",
            "Another app claims this folder. Nothing was changed."
        )
        .into());
    }
    if std::env::current_exe()
        .ok()
        .and_then(|exe| fs::canonicalize(exe).ok())
        .is_some_and(|exe| overlaps(&exe, &folder))
        || crate::app_usage::running_in_folder(&folder) != Some(false)
    {
        return Err(tr!(
            "请先关闭正在运行的应用。",
            "Close the running application first."
        )
        .into());
    }

    let parent = open_parent(view).map_err(registry_error)?;
    let row = open_plain(&parent, &key_name, view).map_err(registry_error)?;
    let written = read_leaf(&row).map_err(registry_error)?;
    for flag in ["SystemComponent", "NoRemove", "WindowsInstaller"] {
        let present = written
            .values
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(flag));
        if present && row.get_value::<u32, _>(flag).ok() != Some(0) {
            return Err(tr!(
                "不支持系统项、受保护项或 MSI 安装项。",
                "System, protected, and MSI registrations are not supported."
            )
            .into());
        }
    }
    for flag in ["ParentKeyName", "ReleaseType"] {
        if written
            .values
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(flag))
            && row.get_value::<String, _>(flag).ok().as_deref() != Some("")
        {
            return Err(tr!(
                "不能移除更新、组件或子安装项。",
                "Updates, components, and child installations are not eligible."
            )
            .into());
        }
    }
    let field = |name| row.get_value::<String, _>(name).unwrap_or_default();
    let raw = field("UninstallString");
    let expected_raw = match &current.uninstall {
        Some(core::UninstallSpec::Desktop(value)) => value.as_str(),
        _ => "",
    };
    if raw.to_ascii_lowercase().contains("msiexec") {
        return Err(tr!(
            "不支持 MSI 安装项。",
            "MSI registrations are not supported."
        )
        .into());
    }
    if field("DisplayName") != current.name
        || field("Publisher") != current.publisher
        || field("DisplayVersion") != current.version
        || raw.trim() != expected_raw.trim()
        || Some(PathBuf::from(field("InstallLocation").trim())) != current.install_location
    {
        return Err(changed());
    }
    let folder_created = fs::metadata(&folder).map_err(file_error)?.creation_time();
    let registration = format!(r"{REG_PARENT}\{key_name}");
    // Reject unrepresentable registration/value names and data before surfacing a
    // confirmation; never improvise a lossy registry export after moving files.
    let _ = encode_backup(&registration, &written.values).map_err(registry_error)?;
    Ok(Plan {
        folder,
        registration,
        app: current.clone(),
        key_name,
        view,
        written,
        folder_created,
    })
}

pub(crate) fn execute(plan: Plan) -> Result<Outcome, String> {
    let actual = preview(&plan.app)?;
    if actual.folder != plan.folder
        || actual.registration != plan.registration
        || actual.written != plan.written
        || actual.folder_created != plan.folder_created
    {
        return Err(changed());
    }
    let bytes =
        encode_backup(&plan.registration, &actual.written.values).map_err(registry_error)?;
    let slot = reserve_recovery().map_err(file_error)?;
    let staged = slot.join("data");
    fs::create_dir(&staged).map_err(file_error)?;
    let destination = staged.join(plan.folder.file_name().ok_or_else(changed)?);
    let original = plan.app.install_location.as_ref().ok_or_else(changed)?;
    let instructions = format!(
        "{title}\r\n\r\n{restore_folder}\r\n{original}\r\n\r\n{restore_registry}\r\n{registry}\r\n",
        title = tr!(
            "LastTrace 强制移除恢复说明",
            "LastTrace force-removal recovery"
        ),
        restore_folder = tr!(
            "将 data 中的文件夹移回以下原路径。若已有新安装，请不要覆盖。",
            "Move the folder in data back to this original path. Do not overwrite a newer installation."
        ),
        restore_registry = tr!(
            "在原 Windows 用户下，确认以下卸载键不存在后，可在注册表编辑器中导入 uninstall-entry.reg 恢复原值。该备份不是系统还原点。",
            "From the original Windows account, verify this uninstall key does not exist before importing uninstall-entry.reg in Registry Editor. This is not a system restore point."
        ),
        original = original.display(),
        registry = &plan.registration
    );
    let backup_file = slot.join("uninstall-entry.reg");
    write_new(&backup_file, &bytes).map_err(file_error)?;
    if fs::read(&backup_file).map_err(file_error)? != bytes {
        return Err(file_error(invalid(
            "Registry recovery bytes could not be verified",
        )));
    }
    write_new(&slot.join("restore.txt"), instructions.as_bytes()).map_err(file_error)?;
    // Refuse a target that was replaced while we created the recovery copy.
    if core::leftover_preview(&plan.app).as_slice() != [plan.folder.clone()]
        || fs::metadata(&plan.folder)
            .map_err(file_error)?
            .creation_time()
            != plan.folder_created
        || !crate::windows::real_directory(&staged)
        || crate::app_usage::running_in_folder(&plan.folder) != Some(false)
    {
        return Err(changed());
    }
    let parent = open_parent(plan.view).map_err(registry_error)?;
    let row = open_plain(&parent, &plan.key_name, plan.view).map_err(registry_error)?;
    if read_leaf(&row).map_err(registry_error)? != plan.written {
        return Err(changed());
    }
    drop(row);
    // Rename the reviewed folder to its fresh, private recovery directory.
    // There is no recursive delete, overwrite, cross-volume copy or shell.
    fs::rename(&plan.folder, &destination).map_err(file_error)?;
    let remove = (|| {
        let row = open_plain(&parent, &plan.key_name, plan.view)?;
        if read_leaf(&row)? != plan.written {
            return Err(invalid("Registration changed during review"));
        }
        drop(row);
        parent.delete_subkey_with_flags(&plan.key_name, plan.view)
    })();
    if let Err(error) = remove {
        if crate::windows::real_directory(&destination)
            && crate::windows::real_directory(original.parent().ok_or_else(changed)?)
            && fs::symlink_metadata(original)
                .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
            && fs::rename(&destination, original).is_ok()
        {
            return Err(trf!(
                "无法移除卸载项；安装文件夹已回到原位置：{}",
                "Could not remove the uninstall entry; the installation folder was restored: {}",
                error
            ));
        }
        return Err(trf!(
            "无法移除卸载项，也未能安全移回文件夹。恢复副本在 {}。错误：{}",
            "Could not remove the uninstall entry or safely restore the folder. Recovery copy: {}. Error: {}",
            slot.display(),
            error
        ));
    }
    match parent.open_subkey_with_options_flags(
        &plan.key_name,
        REG_OPTION_OPEN_LINK,
        KEY_READ | plan.view,
    ) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Outcome { recovery_dir: slot }),
        _ => Err(trf!(
            "文件夹已移到 {}；无法确认卸载登记已移除，请刷新检查。",
            "The folder was moved to {} but registry removal could not be verified. Refresh to check.",
            slot.display()
        )),
    }
}

fn target(app: &AppEntry) -> Option<(String, u32)> {
    if app.kind != AppKind::Desktop {
        return None;
    }
    let mut parts = app.id.splitn(3, ':');
    if parts.next()? != "HKCU" {
        return None;
    }
    let view = match parts.next()? {
        "64" => KEY_WOW64_64KEY,
        "32" => KEY_WOW64_32KEY,
        _ => return None,
    };
    let key = parts.next()?;
    if key.is_empty()
        || key.contains('�')
        || key
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '/' | '[' | ']'))
    {
        return None;
    }
    Some((key.to_owned(), view))
}

fn same_app(a: &AppEntry, b: &AppEntry) -> bool {
    a.kind == b.kind
        && a.id == b.id
        && a.name == b.name
        && a.publisher == b.publisher
        && a.version == b.version
        && a.install_date == b.install_date
        && a.install_location == b.install_location
        && a.uninstall == b.uninstall
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let fold = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let (a, b) = (fold(a), fold(b));
    a == b
        || a.strip_prefix(&b)
            .is_some_and(|tail| tail.starts_with('\\'))
        || b.strip_prefix(&a)
            .is_some_and(|tail| tail.starts_with('\\'))
}

fn open_parent(view: u32) -> io::Result<RegKey> {
    PARENT
        .split('\\')
        .try_fold(RegKey::predef(HKEY_CURRENT_USER), |parent, name| {
            open_plain(&parent, name, view)
        })
}

fn open_plain(parent: &RegKey, name: &str, view: u32) -> io::Result<RegKey> {
    let key = parent.open_subkey_with_options_flags(name, REG_OPTION_OPEN_LINK, KEY_READ | view)?;
    match key.get_raw_value("SymbolicLinkValue") {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(key),
        _ => Err(invalid("Registry link or unreadable link metadata")),
    }
}

fn read_leaf(key: &RegKey) -> io::Result<Snapshot> {
    let before = key.query_info()?;
    if before.sub_keys != 0
        || key.enum_keys().next().is_some()
        || before.values > 1024
        || before.max_class_len != 0
        || before.max_value_len > 262_144
    {
        return Err(invalid("Non-leaf or unsupported uninstall entry"));
    }
    let mut values = key.enum_values().collect::<io::Result<Vec<_>>>()?;
    values.sort_by(|a, b| a.0.cmp(&b.0));
    let after = key.query_info()?;
    let time = |info: &winreg::RegKeyMetadata| {
        (
            info.last_write_time.dwLowDateTime,
            info.last_write_time.dwHighDateTime,
        )
    };
    if after.sub_keys != 0 || time(&before) != time(&after) || values.len() != after.values as usize
    {
        return Err(invalid("Registration changed while being read"));
    }
    Ok(Snapshot {
        values,
        last_write: time(&after),
    })
}

fn encode_backup(registration: &str, values: &[(String, RegValue)]) -> io::Result<Vec<u8>> {
    use std::fmt::Write as _;
    let mut text = format!("Windows Registry Editor Version 5.00\r\n\r\n[{registration}]\r\n");
    if values
        .iter()
        .map(|(_, value)| value.bytes.len())
        .sum::<usize>()
        > 2_097_152
    {
        return Err(invalid(
            "Uninstall registration exceeds recoverable backup size",
        ));
    }
    for (name, value) in values {
        if name.chars().any(char::is_control)
            || name.contains('\u{fffd}')
            || name.encode_utf16().count() > 120
        {
            return Err(invalid("Cannot faithfully export the value name"));
        }
        if name.is_empty() {
            text.push('@');
        } else {
            write!(
                text,
                "\"{}\"",
                name.replace('\\', "\\\\").replace('"', "\\\"")
            )
            .unwrap();
        }
        let tag = match value.vtype {
            REG_SZ => "hex(1)",
            REG_EXPAND_SZ => "hex(2)",
            REG_BINARY => "hex",
            REG_DWORD => "hex(4)",
            REG_MULTI_SZ => "hex(7)",
            REG_QWORD => "hex(b)",
            _ => return Err(invalid("Unsupported value type in uninstall entry")),
        };
        write!(text, "={tag}:").unwrap();
        for (i, byte) in value.bytes.iter().enumerate() {
            if i != 0 {
                if i % 20 == 0 {
                    text.push_str(",\\\r\n  ");
                } else {
                    text.push(',');
                }
            }
            write!(text, "{byte:02x}").unwrap();
        }
        text.push_str("\r\n");
    }
    text.push_str("\r\n");
    Ok([0xff, 0xfe]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect())
}

fn reserve_recovery() -> io::Result<PathBuf> {
    let local = crate::windows::local_app_data().map_err(|error| io::Error::other(error))?;
    if !crate::windows::real_directory(&local) {
        return Err(invalid("Local AppData is not a regular local folder"));
    }
    let mut base = local;
    for segment in ["LastTrace", "ForceRemoval"] {
        base.push(segment);
        match fs::create_dir(&base) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !crate::windows::real_directory(&base) {
            return Err(invalid("Recovery location is not a regular local folder"));
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let slot = base.join(format!("{}-{}", stamp.as_nanos(), std::process::id()));
    fs::create_dir(&slot)?;
    Ok(slot)
}

fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn registry_error(error: io::Error) -> String {
    trf!(
        "无法安全读取或备份该卸载项：{}",
        "Could not safely read or back up the uninstall entry: {}",
        error
    )
}
fn file_error(error: io::Error) -> String {
    trf!(
        "无法准备恢复或移动安装目录：{}",
        "Could not prepare recovery or move the installation folder: {}",
        error
    )
}
fn changed() -> String {
    tr!(
        "已确认的注册表项或文件夹发生变化。请刷新后重新确认。",
        "The reviewed registry entry or folder changed. Refresh and review it again."
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_preserves_type_raw_bytes_and_quotes() {
        let reg = encode_backup(
            r"HKEY_CURRENT_USER\Software\Demo",
            &[
                (
                    String::new(),
                    RegValue {
                        bytes: vec![1, 2, 255],
                        vtype: REG_BINARY,
                    },
                ),
                (
                    r#"Quote"\Name"#.to_owned(),
                    RegValue {
                        bytes: vec![65, 0, 0, 0],
                        vtype: REG_SZ,
                    },
                ),
                (
                    "Count".to_owned(),
                    RegValue {
                        bytes: vec![0xff; 4],
                        vtype: REG_DWORD,
                    },
                ),
            ],
        )
        .unwrap();
        assert_eq!(reg[..2], [0xff, 0xfe]);
        let text = String::from_utf16(
            &reg[2..]
                .chunks_exact(2)
                .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(text.contains("@=hex:01,02,ff\r\n"));
        assert!(text.contains(r#""Quote\"\\Name"=hex(1):41,00,00,00"#));
        assert!(text.contains("\"Count\"=hex(4):ff,ff,ff,ff"));
    }

    #[test]
    fn path_matching_respects_windows_case_and_component_boundary() {
        assert!(overlaps(
            Path::new(r"C:\Users\Demo\App"),
            Path::new(r"c:/users/demo/app/Sub")
        ));
        assert!(!overlaps(
            Path::new(r"C:\Users\Demo\App"),
            Path::new(r"C:\Users\Demo\Application")
        ));
    }

    #[test]
    fn unsafe_backup_value_names_and_links_are_rejected() {
        for (name, vtype) in [("newline\r\n", REG_SZ), ("link", REG_LINK)] {
            assert!(
                encode_backup(
                    r"HKEY_CURRENT_USER\Software\Demo",
                    &[(
                        name.to_owned(),
                        RegValue {
                            bytes: vec![1],
                            vtype
                        }
                    ),]
                )
                .is_err()
            );
        }
    }
}
