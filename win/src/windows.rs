//! Documented Windows registrations only; no shell dispatch for Win32 commands.
use crate::core::{AppEntry, AppKind, UninstallSpec};
use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString, c_void};
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use winreg::RegKey;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
};

#[path = "steam_size.rs"]
mod steam_size;

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const REPARSE_POINT: u32 = 0x400;

#[repr(C)]
struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}
const FOLDERID_LOCAL_APP_DATA: Guid = Guid {
    a: 0xf1b32785,
    b: 0x6fba,
    c: 0x4fcf,
    d: [0x9d, 0x55, 0x7b, 0x8e, 0x7f, 0x15, 0x70, 0x91],
};

// SHELLEXECUTEINFOW layout per Windows SDK. The union containing hIcon or
// hMonitor is represented by one handle-sized pointer; it is unused here.
#[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
#[cfg_attr(not(target_arch = "x86"), repr(C))]
struct ShellExecuteInfo {
    size: u32,
    mask: u32,
    hwnd: *mut c_void,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: *mut c_void,
    identifier_list: *mut c_void,
    class: *const u16,
    class_key: *mut c_void,
    hot_key: u32,
    icon_or_monitor: *mut c_void,
    process: *mut c_void,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
    fn CommandLineToArgvW(command: *const u16, count: *mut i32) -> *mut *mut u16;
    fn SHGetKnownFolderPath(
        id: *const Guid,
        flags: u32,
        token: *mut c_void,
        path: *mut *mut u16,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
    fn FileTimeToSystemTime(filetime: *const FILETIME, systemtime: *mut SYSTEMTIME) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetSystemDirectoryW(buffer: *mut u16, count: u32) -> u32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(memory: *mut c_void);
}

#[link(name = "msi")]
unsafe extern "system" {
    fn MsiGetProductInfoExW(
        product: *const u16,
        user: *const u16,
        context: u32,
        property: *const u16,
        value: *mut u16,
        length: *mut u32,
    ) -> u32;
}

unsafe fn wide_pointer_to_os(pointer: *const u16) -> OsString {
    let mut len = 0;
    unsafe {
        while pointer.add(len).read() != 0 {
            len += 1;
        }
        OsString::from_wide(std::slice::from_raw_parts(pointer, len))
    }
}

pub(crate) fn local_app_data() -> Result<PathBuf, String> {
    let mut path = std::ptr::null_mut();
    let hr = unsafe {
        SHGetKnownFolderPath(&FOLDERID_LOCAL_APP_DATA, 0, std::ptr::null_mut(), &mut path)
    };
    if hr < 0 || path.is_null() {
        if !path.is_null() {
            unsafe {
                CoTaskMemFree(path.cast());
            }
        }
        return Err(format!("LocalAppData unavailable (HRESULT {hr:#x})"));
    }
    let result = PathBuf::from(unsafe { wide_pointer_to_os(path) });
    unsafe {
        CoTaskMemFree(path.cast());
    }
    if local_dos_path(&result) {
        Ok(result)
    } else {
        Err("LocalAppData is not a local DOS path".into())
    }
}

fn system_directory() -> Result<PathBuf, String> {
    let mut buf = vec![0; 32768];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("Windows System32 directory is unavailable".into());
    }
    let path = PathBuf::from(OsString::from_wide(&buf[..len]));
    if !local_dos_path(&path) {
        return Err("Invalid Windows System32 directory".into());
    }
    Ok(path)
}

pub(crate) fn local_dos_path(path: &Path) -> bool {
    let Some(s) = path.to_str() else { return false };
    // Exclude UNC, device namespaces, alternate streams, wildcards and
    // ambiguous Windows normalization such as a trailing dot/space.
    let bytes = s.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return false;
    }
    if s[3..].contains(['/', ':', '*', '?', '"', '<', '>', '|']) {
        return false;
    }
    if s[3..].trim_end_matches('\\').split('\\').any(|part| {
        part == "."
            || part == ".."
            || part.ends_with(['.', ' '])
            || part.chars().any(char::is_control)
    }) {
        return false;
    }
    matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        && path.is_absolute()
}

pub(crate) fn fixed_local_drive(path: &Path) -> bool {
    if !local_dos_path(path) {
        return false;
    }
    let drive = path.to_str().unwrap().as_bytes()[0];
    let root = [u16::from(drive), 58, 92, 0];
    (unsafe { GetDriveTypeW(root.as_ptr()) }) == 3 // DRIVE_FIXED
}

pub(crate) fn real_directory(path: &Path) -> bool {
    if !local_dos_path(path) {
        return false;
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part.as_os_str());
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&current) else {
            return false;
        };
        if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
            return false;
        }
    }
    true
}

fn text(key: &RegKey, name: &str) -> String {
    key.get_value::<String, _>(name).unwrap_or_default()
}

fn date_ymd(year: u16, month: u16, day: u16) -> Option<String> {
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    (year >= 1980 && year <= 9999 && day > 0 && day <= max_day)
        .then(|| format!("{year:04}/{month:02}/{day:02}"))
}

fn parse_registered_date(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let digits: String = match raw.as_bytes() {
        parts if parts.len() == 8 && parts.iter().all(u8::is_ascii_digit) => raw.to_owned(),
        parts
            if parts.len() == 10 && matches!((parts[4], parts[7]), (b'-', b'-') | (b'/', b'/')) =>
        {
            raw.chars().filter(|&c| c != '-' && c != '/').collect()
        }
        _ => return None,
    };
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    date_ymd(
        digits[..4].parse().ok()?,
        digits[4..6].parse().ok()?,
        digits[6..].parse().ok()?,
    )
}

fn filetime_date(ticks: u64) -> Option<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let now_ticks = 116_444_736_000_000_000_u64
        + now.as_secs() * 10_000_000
        + u64::from(now.subsec_nanos()) / 100;
    if ticks > now_ticks {
        return None;
    }
    let input = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut date = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&input, &mut date) } == 0 {
        return None;
    }
    date_ymd(date.wYear, date.wMonth, date.wDay)
}

fn desktop_install_date(key: &RegKey) -> String {
    if let Some(date) = parse_registered_date(&text(key, "InstallDate")).or_else(|| {
        key.get_value::<u32, _>("InstallDate")
            .ok()
            .and_then(|value| parse_registered_date(&value.to_string()))
    }) {
        return if key.get_value::<u32, _>("WindowsInstaller").unwrap_or(0) == 1 {
            format!("{date}（安装/维护）")
        } else {
            date
        };
    }
    // A registry key can be rewritten by a repair or update. This is never
    // presented as the original installation date.
    key.query_info()
        .ok()
        .and_then(|info| {
            let t = info.last_write_time;
            filetime_date((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime))
        })
        .map(|date| format!("{date}（注册表估算）"))
        .unwrap_or_default()
}

fn store_install_date(raw: Option<String>, path: Option<&Path>, full_name: &str) -> String {
    if let Some(date) = raw.as_deref().and_then(parse_registered_date) {
        return format!("{date}（安装/更新）");
    }
    path.filter(|p| {
        p.file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.eq_ignore_ascii_case(full_name))
    })
    .and_then(|p| fs::symlink_metadata(p).ok())
    .filter(|m| m.is_dir() && m.file_attributes() & REPARSE_POINT == 0)
    .and_then(|m| filetime_date(m.creation_time()))
    .map(|date| format!("{date}（包目录估算）"))
    .unwrap_or_default()
}

// No install directory alone is normal. Suppress only strongly malformed
// registry text, not legitimate entries with a missing InstallLocation.
fn malformed_registration(name: &str, publisher: &str, install_dir: Option<&Path>) -> bool {
    if install_dir.is_some() || name.chars().take(72).count() < 72 {
        return false;
    }
    let name = name.to_ascii_lowercase();
    let publisher = publisher.to_ascii_lowercase();
    let path_leak = publisher.contains("file:///") || publisher.contains("s-1-5-21-");
    path_leak && name.match_indices(".exe").take(2).count() == 2
}

fn desktop_inventory_parts(include_hidden: bool) -> (Vec<AppEntry>, Vec<String>, bool) {
    let mut apps = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    let mut queried = false;
    for (scope, root) in [("HKLM", HKEY_LOCAL_MACHINE), ("HKCU", HKEY_CURRENT_USER)] {
        for (view, access) in [("64", KEY_WOW64_64KEY), ("32", KEY_WOW64_32KEY)] {
            let key =
                match RegKey::predef(root).open_subkey_with_flags(UNINSTALL, KEY_READ | access) {
                    Ok(key) => {
                        queried = true;
                        key
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        queried = true;
                        continue;
                    }
                    Err(e) => {
                        warnings.push(format!("{scope} {view}-bit inventory: {e}"));
                        continue;
                    }
                };
            let mut unreadable = 0;
            for name in key.enum_keys() {
                let Ok(name) = name else {
                    unreadable += 1;
                    continue;
                };
                let Ok(row) = key.open_subkey_with_flags(&name, KEY_READ | access) else {
                    unreadable += 1;
                    continue;
                };
                let display_name = text(&row, "DisplayName");
                if !include_hidden
                    && (display_name.trim().is_empty()
                        || !text(&row, "ParentKeyName").is_empty()
                        || !text(&row, "ReleaseType").is_empty())
                {
                    continue;
                }
                let protected = row.get_value::<u32, _>("SystemComponent").unwrap_or(0) != 0
                    || row.get_value::<u32, _>("NoRemove").unwrap_or(0) != 0;
                let raw = text(&row, "UninstallString");
                let location = text(&row, "InstallLocation");
                let install_location = PathBuf::from(location.trim());
                let install_location =
                    local_dos_path(&install_location).then_some(install_location);
                let publisher = text(&row, "Publisher");
                if !include_hidden
                    && malformed_registration(
                        &display_name,
                        &publisher,
                        install_location.as_deref(),
                    )
                {
                    continue;
                }
                let version = text(&row, "DisplayVersion");
                if !seen.insert((
                    scope,
                    name.to_ascii_lowercase(),
                    raw.clone(),
                    location,
                    display_name.clone(),
                    version.clone(),
                )) {
                    continue;
                }
                let uninstall =
                    (!protected && !raw.trim().is_empty()).then_some(UninstallSpec::Desktop(raw));
                apps.push(AppEntry {
                    id: format!("{scope}:{view}:{name}"),
                    name: display_name,
                    publisher,
                    version,
                    install_date: desktop_install_date(&row),
                    size_kib: row
                        .get_value::<u32, _>("EstimatedSize")
                        .ok()
                        .filter(|&kib| kib > 0)
                        .map(u64::from),
                    size_from_steam_manifest: false,
                    kind: AppKind::Desktop,
                    install_location,
                    uninstall,
                });
            }
            if unreadable != 0 {
                warnings.push(format!(
                    "{scope} {view}-bit inventory: {unreadable} entries could not be read"
                ));
            }
        }
    }
    (apps, warnings, queried)
}

// Recovery uses only desktop registrations, including hidden possible folder
// owners. It neither queries the Store nor runs any PowerShell helper.
pub(crate) fn desktop_inventory_for_recovery() -> Result<Vec<AppEntry>, String> {
    let (apps, warnings, queried) = desktop_inventory_parts(true);
    if !queried || !warnings.is_empty() {
        return Err(warnings.join("\n"));
    }
    Ok(apps)
}

fn fill_steam_sizes(apps: &mut [AppEntry]) {
    let pending: BTreeSet<_> = apps
        .iter()
        .filter(|entry| entry.kind == AppKind::Desktop && entry.size_kib.is_none())
        .filter_map(|entry| steam_size::registered_app_id(&entry.id))
        .collect();
    if pending.is_empty() {
        return;
    }
    let mut roots = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(steam) = RegKey::predef(root)
                .open_subkey_with_flags(r"SOFTWARE\Valve\Steam", KEY_READ | view)
            else {
                continue;
            };
            for value in ["SteamPath", "InstallPath"] {
                let raw = text(&steam, value);
                let path = PathBuf::from(raw.trim().replace('/', "\\"));
                if fixed_local_drive(&path) && real_directory(&path) {
                    roots.push(path);
                }
            }
        }
    }
    let sizes = steam_size::registered_sizes(roots, &pending, |p| {
        fixed_local_drive(p) && real_directory(p)
    });
    for entry in apps
        .iter_mut()
        .filter(|a| a.kind == AppKind::Desktop && a.size_kib.is_none())
    {
        if let Some(size) = steam_size::registered_app_id(&entry.id).and_then(|id| sizes.get(&id)) {
            entry.size_kib = Some(*size);
            entry.size_from_steam_manifest = true;
        }
    }
}

pub fn inventory_with_warnings() -> Result<(Vec<AppEntry>, Vec<String>), String> {
    let (mut apps, mut warnings, mut queried) = desktop_inventory_parts(false);
    fill_steam_sizes(&mut apps);
    match store_inventory() {
        Ok(store) => {
            queried = true;
            apps.extend(store);
        }
        Err(e) => warnings.push(format!("Current-user Store inventory: {e}")),
    }
    if !queried {
        return Err(warnings.join("\n"));
    }
    apps.sort_by_cached_key(|e| e.name.to_lowercase());
    Ok((apps, warnings))
}

pub(crate) fn powershell(script: &str) -> Result<String, String> {
    let path = system_directory()?
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let output = Command::new(path)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW for the internal metadata/Store helper only.
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Unable to start Windows PowerShell: {e}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let short: String = message.trim().chars().take(400).collect();
        return Err(format!(
            "Windows PowerShell exited with {}; {short}",
            output.status
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| "Invalid PowerShell output encoding".into())
}

// Explicitly Store-signed, removable, non-system, non-framework main
// packages from the currently logged in user. Do not enumerate -AllUsers.
const STORE_FILTER: &str = r"($_.IsFramework -eq $false) -and ($_.IsResourcePackage -eq $false) -and ($_.NonRemovable -eq $false) -and ($_.SignatureKind -eq 'Store') -and ($_.PublisherId -ne '8wekyb3d8bbwe') -and ($_.PublisherId -ne 'cw5n1h2txyewy') -and ($_.Publisher -notlike '*Microsoft*') -and ($_.Name -notlike 'Microsoft.*') -and ($_.Name -notlike 'Windows.*') -and ($_.InstallLocation -notlike '*\Windows\SystemApps\*')";

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Package {
    name: String,
    package_full_name: String,
    publisher: String,
    version: String,
    install_location: Option<String>,
    installed_date: Option<String>,
    eligible: bool,
    is_system: bool,
}

fn store_inventory() -> Result<Vec<AppEntry>, String> {
    let script = format!(
        r"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $dates=@{{}}; try {{ $manager=[Windows.Management.Deployment.PackageManager,Windows.Management.Deployment,ContentType=WindowsRuntime]::new(); foreach ($pkg in $manager.FindPackagesForUser('')) {{ try {{ $date=$pkg.InstalledDate; if ($date -and $date.Year -ge 1980) {{ $dates[$pkg.Id.FullName]=$date.ToString('yyyyMMdd',[Globalization.CultureInfo]::InvariantCulture) }} }} catch {{}} }} }} catch {{}}; $rows=@(Get-AppxPackage -PackageTypeFilter Main | Where-Object {{ -not $_.IsFramework -and -not $_.IsResourcePackage }} | Select-Object Name,PackageFullName,Publisher,@{{Name='Version';Expression={{[string]$_.Version}}}},InstallLocation,@{{Name='InstalledDate';Expression={{ $dates[$_.PackageFullName] }}}},@{{Name='Eligible';Expression={{ [bool]({STORE_FILTER}) }}}},@{{Name='IsSystem';Expression={{ [bool]($_.SignatureKind -eq 'System' -or $_.InstallLocation -like '*\Windows\SystemApps\*') }}}}); ConvertTo-Json -InputObject $rows -Compress"
    );
    let output = powershell(&script)?;
    let packages: Vec<Package> = serde_json::from_str(output.trim())
        .map_err(|e| format!("Could not parse package inventory: {e}"))?;
    Ok(packages
        .into_iter()
        .filter(|p| valid_package_id(&p.package_full_name))
        .map(|p| {
            let install_location = p
                .install_location
                .map(PathBuf::from)
                .filter(|p| local_dos_path(p));
            AppEntry {
                id: format!("Store:{}", p.package_full_name),
                name: p.name,
                publisher: p.publisher,
                version: p.version,
                install_date: store_install_date(
                    p.installed_date,
                    install_location.as_deref(),
                    &p.package_full_name,
                ),
                size_kib: None,
                size_from_steam_manifest: false,
                kind: AppKind::Store,
                install_location,
                uninstall: (p.eligible && !p.is_system)
                    .then_some(UninstallSpec::Store(p.package_full_name)),
            }
        })
        .collect())
}

/// Presentation-only flags. Windows MSI execution still revalidates the exact
/// registry entry and installation scope when the user confirms removal.
pub fn presentation_flags(app: &AppEntry) -> (bool, bool) {
    let mut parts = app.id.splitn(3, ':');
    let scope = parts.next().unwrap_or_default();
    let view = parts.next().unwrap_or_default();
    if app.kind == AppKind::Store {
        let system = app.install_location.as_ref().is_some_and(|p| {
            p.to_string_lossy()
                .to_ascii_lowercase()
                .contains(r"\windows\systemapps\")
        });
        return (system, false);
    }
    let root = match scope {
        "HKLM" => HKEY_LOCAL_MACHINE,
        "HKCU" => HKEY_CURRENT_USER,
        _ => return (false, false),
    };
    let access = match view {
        "64" => KEY_WOW64_64KEY,
        "32" => KEY_WOW64_32KEY,
        _ => return (false, false),
    };
    let Some(entry) = parts.next().filter(|n| !n.contains(['\\', '/'])) else {
        return (false, false);
    };
    let Ok(row) = RegKey::predef(root)
        .open_subkey_with_flags(format!(r"{UNINSTALL}\{entry}"), KEY_READ | access)
    else {
        return (false, false);
    };
    let system = row.get_value::<u32, _>("SystemComponent").unwrap_or(0) != 0;
    let admin = scope == "HKLM"
        && app.uninstall.is_some()
        && row.get_value::<u32, _>("WindowsInstaller").unwrap_or(0) == 1
        && msi_guid(entry);
    (system, admin)
}

fn valid_package_id(s: &str) -> bool {
    if s.len() > 256 {
        return false;
    }
    let parts: Vec<_> = s.split('_').collect();
    let [name, version, arch, resource, publisher] = parts.as_slice() else {
        return false;
    };
    let valid_field = |field: &str| {
        field
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    };
    let v: Vec<_> = version.split('.').collect();
    (3..=50).contains(&name.len())
        && valid_field(name)
        && v.len() == 4
        && v.iter().all(|n| {
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok()
        })
        && matches!(
            *arch,
            "x86" | "x64" | "arm" | "arm64" | "neutral" | "x86a64"
        )
        && (*resource == "~" || (resource.len() <= 30 && valid_field(resource)))
        && publisher.len() == 13
        && publisher
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn remove_store(package_id: &str) -> Result<(), String> {
    if !valid_package_id(package_id) {
        return Err("Invalid Store package identity".into());
    }
    // The only substituted value is rigidly validated and single-quoted.
    // Re-check eligibility at execution time rather than trusting stale UI.
    let script = format!(
        r"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $id='{package_id}'; $rows=@(Get-AppxPackage -PackageTypeFilter Main | Where-Object {{ $_.PackageFullName -ceq $id -and ({STORE_FILTER}) }}); if ($rows.Count -ne 1) {{ throw 'Package was not found or is not eligible for removal' }}; Remove-AppxPackage -Package $rows[0].PackageFullName -ErrorAction Stop"
    );
    powershell(&script).map(|_| ())
}

fn split_command(s: &str) -> Result<Vec<OsString>, String> {
    let s = s.trim_start();
    if s.is_empty() || s.contains(['\0', '\r', '\n']) || s.encode_utf16().count() > 32766 {
        return Err("Invalid registered uninstall command".into());
    }
    let mut count = 0;
    let wide = OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let ptr = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
    if ptr.is_null() || count < 1 {
        if !ptr.is_null() {
            unsafe {
                LocalFree(ptr.cast());
            }
        }
        return Err("Windows could not parse the registered uninstall command".into());
    }
    let args = unsafe {
        let args = std::slice::from_raw_parts(ptr, count as usize)
            .iter()
            .map(|p| wide_pointer_to_os(*p))
            .collect();
        LocalFree(ptr.cast());
        args
    };
    Ok(args)
}

pub(crate) fn registered_uninstaller_path(app: &AppEntry) -> Option<PathBuf> {
    let Some(UninstallSpec::Desktop(raw)) = &app.uninstall else {
        return None;
    };
    split_command(raw)
        .ok()?
        .into_iter()
        .next()
        .map(PathBuf::from)
}

fn msi_guid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 38
        && bytes[0] == b'{'
        && bytes[37] == b'}'
        && (1..37).all(|i| {
            if [9, 14, 19, 24].contains(&i) {
                bytes[i] == b'-'
            } else {
                bytes[i].is_ascii_hexdigit()
            }
        })
}

fn parse_msi_args(args: &[OsString]) -> Option<&str> {
    let first = args.first()?.to_str()?;
    let switch = first.get(..2)?;
    if !["/i", "/x"].iter().any(|s| switch.eq_ignore_ascii_case(s)) {
        return None;
    }
    let guid = match args.len() {
        1 => first.get(2..)?,
        2 if first.len() == 2 => args[1].to_str()?,
        _ => return None,
    };
    msi_guid(guid).then_some(guid)
}

fn desktop_command(raw: &str) -> Result<Command, String> {
    let args = split_command(raw)?;
    let exe = Path::new(&args[0]);
    let name = exe
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let system_dir = system_directory()?;
    if ["msiexec", "msiexec.exe"].contains(&name.as_str()) {
        // Only accept the bare Windows Installer name or its absolute system
        // location. Never execute an msiexec in a registry-provided directory.
        let registered = exe.to_string_lossy();
        let expected = system_dir.join("msiexec.exe");
        if !["msiexec", "msiexec.exe"]
            .iter()
            .any(|n| registered.eq_ignore_ascii_case(n))
            && !registered.eq_ignore_ascii_case(&expected.to_string_lossy())
        {
            return Err("Untrusted Windows Installer path".into());
        }
        let guid =
            parse_msi_args(&args[1..]).ok_or("Only registered MSI product GUIDs are supported")?;
        let mut cmd = Command::new(expected);
        cmd.args(["/x", guid, "/norestart"]);
        return Ok(cmd);
    }
    if !local_dos_path(exe) || !name.ends_with(".exe") {
        return Err("Expected a quoted full path or an unambiguous full path to an .exe; refusing shell dispatch".into());
    }
    let raw = raw.trim_start();
    if !raw.starts_with('"') {
        // Treat an unquoted executable followed by a positional token as
        // ambiguous: it may actually be the first word of a longer path.
        let prefix = args[0].to_str().ok_or("Invalid executable encoding")?;
        let suffix = raw
            .strip_prefix(prefix)
            .ok_or("Ambiguous executable encoding")?;
        let next = suffix.trim_start();
        if !next.is_empty() && !next.starts_with(['/', '-']) {
            return Err("Unquoted registration has an ambiguous executable path".into());
        }
    } else if raw[1..]
        .split_once('"')
        .is_none_or(|(_, tail)| !tail.is_empty() && !tail.starts_with([' ', '\t']))
    {
        return Err("Malformed quoted executable path in registration".into());
    }
    let parent = exe.parent().ok_or("No registered executable directory")?;
    if !real_directory(parent) {
        return Err("The registered executable directory is unavailable or redirected".into());
    }
    let metadata = fs::symlink_metadata(exe)
        .map_err(|e| format!("Registered executable is unavailable: {e}"))?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err("Registered uninstaller is not a regular executable file".into());
    }
    let path = exe.to_string_lossy().to_ascii_lowercase();
    if system_dir.parent().is_some_and(|root| {
        path.starts_with(&format!(
            "{}\\",
            root.to_string_lossy().to_ascii_lowercase()
        ))
    }) {
        return Err("Windows executables are not used as uninstall intermediaries".into());
    }
    if [
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "wscript.exe",
        "cscript.exe",
        "rundll32.exe",
        "regsvr32.exe",
        "mshta.exe",
        "msbuild.exe",
        "dotnet.exe",
        "python.exe",
        "pythonw.exe",
        "node.exe",
        "java.exe",
        "javaw.exe",
        "bash.exe",
        "sh.exe",
        "wsl.exe",
        "explorer.exe",
        "reg.exe",
        "wmic.exe",
        "control.exe",
        "schtasks.exe",
    ]
    .contains(&name.as_str())
    {
        return Err(
            "Shells, script hosts and system dispatchers are not used as uninstallers".into(),
        );
    }
    let mut cmd = Command::new(exe);
    cmd.current_dir(parent).args(&args[1..]);
    Ok(cmd)
}

// Elevation is never based on a command alone. Re-read the exact HKLM MSI
// registration and bind its key to the earlier user-confirmed app and MSI GUID.
fn machine_msi_guid(app: &AppEntry, raw: &str) -> Option<String> {
    let (scope_view, key_name) = app.id.rsplit_once(':')?;
    let view = match scope_view {
        "HKLM:64" => KEY_WOW64_64KEY,
        "HKLM:32" => KEY_WOW64_32KEY,
        _ => return None,
    };
    if !msi_guid(key_name) {
        return None;
    }
    let args = split_command(raw).ok()?;
    let [exe, arguments @ ..] = args.as_slice() else {
        return None;
    };
    let exe = exe.to_str()?;
    let expected = system_directory().ok()?.join("msiexec.exe");
    if !["msiexec", "msiexec.exe"]
        .iter()
        .any(|name| exe.eq_ignore_ascii_case(name))
        && !exe.eq_ignore_ascii_case(expected.to_str()?)
    {
        return None;
    }
    let guid = parse_msi_args(arguments)?;
    if !key_name.eq_ignore_ascii_case(guid) {
        return None;
    }
    let row = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(format!(r"{UNINSTALL}\{key_name}"), KEY_READ | view)
        .ok()?;
    if row.get_value::<u32, _>("WindowsInstaller").ok()? != 1
        || text(&row, "UninstallString") != raw
        || text(&row, "DisplayName") != app.name
        || text(&row, "Publisher") != app.publisher
        || text(&row, "DisplayVersion") != app.version
        || row.get_value::<u32, _>("SystemComponent").unwrap_or(0) != 0
        || row.get_value::<u32, _>("NoRemove").unwrap_or(0) != 0
        || !text(&row, "ParentKeyName").is_empty()
        || !text(&row, "ReleaseType").is_empty()
    {
        return None;
    }
    // Win32 Installer independently verifies a real installed machine
    // product, not merely an uninstall listing that claims to be one.
    // Refuse ambiguous identities also registered in the current user's context.
    let code: Vec<_> = guid.encode_utf16().chain(std::iter::once(0)).collect();
    let state: Vec<_> = "State".encode_utf16().chain(std::iter::once(0)).collect();
    let query_state = |context| {
        let mut buffer = [0_u16; 8];
        let mut len = buffer.len() as u32;
        let result = unsafe {
            MsiGetProductInfoExW(
                code.as_ptr(),
                std::ptr::null(),
                context,
                state.as_ptr(),
                buffer.as_mut_ptr(),
                &mut len,
            )
        };
        (result, len, buffer[0])
    };
    let (status, len, value) = query_state(4); // MSIINSTALLCONTEXT_MACHINE
    const ERROR_UNKNOWN_PRODUCT: u32 = 1605;
    if status != 0 || len != 1 || value != b'5' as u16
        || query_state(1).0 != ERROR_UNKNOWN_PRODUCT // MSIINSTALLCONTEXT_USERMANAGED
        || query_state(2).0 != ERROR_UNKNOWN_PRODUCT
    // MSIINSTALLCONTEXT_USERUNMANAGED
    {
        return None;
    }
    Some(guid.to_owned())
}

fn request_msi_uninstall(guid: &str) -> Result<(), String> {
    if !msi_guid(guid) {
        return Err("Invalid product GUID".into());
    }
    let directory = system_directory()?;
    let executable = directory.join("msiexec.exe");
    let wide = |s: &OsStr| {
        s.encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    let file = wide(executable.as_os_str());
    let directory = wide(directory.as_os_str());
    let parameters = wide(OsStr::new(&format!("/x {guid} /norestart")));
    let verb = wide(OsStr::new("runas"));

    // ShellExecuteEx uses the standard visible UAC prompt. No command
    // interpreter, user-controlled handler, shell parameters or token tricks.
    // COM apartment is scoped to this worker call and balanced on every exit.
    let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), 0x2 | 0x4) };
    if hr < 0 {
        return Err(format!(
            "Could not initialize Windows Installer prompt (HRESULT {hr:#x})"
        ));
    }
    struct ComScope;
    impl Drop for ComScope {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    let _com = ComScope;
    let mut info: ShellExecuteInfo = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<ShellExecuteInfo>() as u32;
    info.mask = 0x40 | 0x100; // SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC
    info.verb = verb.as_ptr();
    info.file = file.as_ptr();
    info.parameters = parameters.as_ptr();
    info.directory = directory.as_ptr();
    info.show = 1; // SW_SHOWNORMAL
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(1223) {
            return Err("Windows Installer elevation was canceled".into());
        }
        return Err(format!("Could not open Windows Installer: {e}"));
    }

    let handle = info.process;
    if handle.is_null() {
        return Err("Windows did not return an Installer process handle; check whether it completed before retrying".into());
    }
    struct ProcessHandle(*mut c_void);
    impl Drop for ProcessHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    let handle = ProcessHandle(handle);
    if unsafe { WaitForSingleObject(handle.0, u32::MAX) } != 0 {
        return Err(format!(
            "Could not wait for Windows Installer: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut code = 0;
    if unsafe { GetExitCodeProcess(handle.0, &mut code) } == 0 {
        return Err(format!(
            "Could not read Windows Installer status: {}",
            std::io::Error::last_os_error()
        ));
    }
    match code {
        0 => Ok(()),
        1641 | 3010 => Err(format!(
            "Windows Installer reported that a restart is needed ({code}). Refresh inventory after restarting."
        )),
        1602 => Err("Windows Installer operation was canceled".into()),
        _ => Err(format!("Windows Installer exited with code {code}")),
    }
}

/// Called only after explicit user confirmation. Waits for the registered
/// process; a vendor uninstaller may start a worker and exit before it finishes.
pub fn uninstall(app: &AppEntry) -> Result<(), String> {
    match (app.kind, app.uninstall.as_ref()) {
        (AppKind::Store, Some(UninstallSpec::Store(package_id))) => remove_store(package_id),
        (AppKind::Desktop, Some(UninstallSpec::Desktop(raw))) => {
            if let Some(guid) = machine_msi_guid(app, raw) {
                return request_msi_uninstall(&guid);
            }
            let mut cmd = desktop_command(raw)?;
            let status = cmd.status().map_err(|e| format!("Could not start registered uninstaller: {e}. No elevation or alternative command was attempted."))?;
            if status.success() {
                Ok(())
            } else if matches!(status.code(), Some(1641 | 3010)) {
                Err(format!(
                    "The uninstaller exited with {status}; Windows Installer uses this code for a restart. Refresh inventory after restarting."
                ))
            } else {
                Err(format!("Registered uninstaller exited with {status}"))
            }
        }
        _ => Err("No eligible registered uninstaller is available".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_metadata_is_not_treated_as_an_app_without_path() {
        let junk = format!("{}Tool.exeHelper.exe", "noise".repeat(25));
        assert!(malformed_registration(
            &junk,
            "Vendor file:///C:/Temp",
            None
        ));
        assert!(!malformed_registration(
            "Normal app without folder",
            "Vendor",
            None
        ));
        assert!(!malformed_registration(&junk, "Vendor", None));
        assert!(!malformed_registration(
            &junk,
            "Vendor file:///C:/Temp",
            Some(Path::new(r"C:\Tools\Vendor")),
        ));
    }

    #[test]
    fn date_parser_accepts_iso_and_leap_days_only() {
        assert_eq!(
            parse_registered_date("20240229").as_deref(),
            Some("2024/02/29")
        );
        assert_eq!(
            parse_registered_date("2026-12-09").as_deref(),
            Some("2026/12/09")
        );
        assert_eq!(
            parse_registered_date("2026/12/09").as_deref(),
            Some("2026/12/09")
        );
        assert!(parse_registered_date("20250229").is_none());
        assert!(parse_registered_date("2026/12-09").is_none());
        assert!(parse_registered_date("not a date").is_none());
    }
    #[test]
    fn package_identity_does_not_accept_powershell_syntax() {
        assert!(valid_package_id("Vendor.Test_2.3.100.0_x64__abcdef1234567"));
        for bad in [
            "bad",
            "Vendor.Test_2.3.100.0_x64__abcdef1234567';exit",
            "Vendor.Test_2.3.100.0_x64__ABCDEFGHIJKLM",
            "Vendor.Test_2.3.65536.0_x64__abcdef1234567",
            "Vendor.Test_+1.3.0.0_x64__abcdef1234567",
        ] {
            assert!(!valid_package_id(bad));
        }
    }

    #[test]
    fn parse_windows_paths_and_msi_scope() {
        assert!(local_dos_path(Path::new(
            r"C:\Program Files\Example\uninstall.exe"
        )));
        for bad in [
            r"C:relative.exe",
            r"C:\Folder\..\Setup.exe",
            r"\\server\share\setup.exe",
            r"C:\Dir\setup.exe:stream",
            r"\\?\C:\setup.exe",
            r"C:\setup.exe.",
        ] {
            assert!(!local_dos_path(Path::new(bad)));
        }
        let guid = "{12121212-ABCD-ef12-0000-123456789012}";
        assert_eq!(parse_msi_args(&[format!("/I{guid}").into()]), Some(guid));
        assert_eq!(parse_msi_args(&["/x".into(), guid.into()]), Some(guid));
        assert!(parse_msi_args(&["/x".into(), guid.into(), "/quiet".into()]).is_none());
        assert!(parse_msi_args(&["/x".into(), "setup.msi".into()]).is_none());
    }

    #[test]
    fn parses_quoted_registered_executable() {
        let args =
            split_command(r#""C:\Program Files\Test App\Uninstall.exe" /remove "item name""#)
                .unwrap();
        assert_eq!(
            args,
            [
                r"C:\Program Files\Test App\Uninstall.exe",
                "/remove",
                "item name"
            ]
            .map(OsString::from)
        );
    }
}
