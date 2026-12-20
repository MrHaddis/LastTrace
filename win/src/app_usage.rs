//! Optional local evidence. This module never records usage or changes the registry.
use crate::core::{AppEntry, AppKind};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString, c_void};
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::FILETIME;
use winreg::RegKey;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_BINARY,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub running: bool,
    pub last_used: Option<String>,
    pub source: Option<&'static str>,
}

const HISTORY_SOURCE: &str =
    "Windows Explorer UserAssist (current-user shell activity; incomplete)";
const SHORTCUT_SOURCE: &str = "Windows Explorer 当前用户快捷方式记录，经目标路径匹配";
const BAM_SOURCE: &str = "Windows 执行记录（不一定是手动打开）";
const PROCESS_SOURCE: &str = "Windows 当前会话仍在运行的进程启动时间";
const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const USER_ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist\{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}\Count";
const USER_ASSIST_LINKS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist\{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}\Count";
const FILETIME_UNIX: u64 = 116_444_736_000_000_000;
const TICKS_SECOND: u64 = 10_000_000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn GetLogicalDrives() -> u32;
    fn QueryDosDeviceW(drive: *const u16, target: *mut u16, size: u32) -> u32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn K32EnumProcesses(ids: *mut u32, bytes: u32, written: *mut u32) -> i32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(
        handle: *mut c_void,
        flags: u32,
        path: *mut u16,
        chars: *mut u32,
    ) -> i32;
    fn GetProcessTimes(
        handle: *mut c_void,
        creation: *mut FILETIME,
        exit: *mut FILETIME,
        kernel: *mut FILETIME,
        user: *mut FILETIME,
    ) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn GetPackageFullName(handle: *mut c_void, chars: *mut u32, name: *mut u16) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[repr(C)]
struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(
        guid: *const Guid,
        flags: u32,
        token: *mut c_void,
        output: *mut *mut u16,
    ) -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(memory: *mut c_void);
}

fn known_history_folder(id: &str) -> Option<PathBuf> {
    if ![
        "905E63B6-C1BF-494E-B29C-65B732D3D21A", // Program Files
        "7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E", // Program Files (x86)
        "6D809377-6AF0-444B-8957-A3773F02200E", // Program Files (x64)
        "F1B32785-6FBA-4FCF-9D55-7B8E7F157091", // LocalAppData
        "B4BFCC3A-DB2C-424C-B029-7FE99A87C641", // Desktop
        "FD228CB7-AE11-4AE3-864C-16F3910AB8FE", // System (x86)
        "1AC14E77-02E7-4E5D-B744-2EB1AE5198B7", // System
        "F38BF404-1D43-42F2-9305-67DE0B28FC23", // Windows
        "625B53C3-AB48-4EC1-BA1F-A1EF4146FC19", // Start Menu
        "A77F5D77-2E2B-44C3-A6A2-ABA601054A51", // Programs (Start Menu)
        "A4115719-D62E-491D-AA7C-E74B8BE3B067", // Common Start Menu
        "0139D44E-6AFE-49F2-8690-3DAFCAE6FFB8", // Common Programs
        "C4AA340D-F20F-4863-AFEF-F87EF2E6BA25", // Public Desktop
    ]
    .iter()
    .any(|known| id.eq_ignore_ascii_case(known))
    {
        return None;
    }
    let hex = |start, end| u64::from_str_radix(id.get(start..end)?, 16).ok();
    let guid = Guid {
        a: hex(0, 8)? as u32,
        b: hex(9, 13)? as u16,
        c: hex(14, 18)? as u16,
        d: [
            hex(19, 21)? as u8,
            hex(21, 23)? as u8,
            hex(24, 26)? as u8,
            hex(26, 28)? as u8,
            hex(28, 30)? as u8,
            hex(30, 32)? as u8,
            hex(32, 34)? as u8,
            hex(34, 36)? as u8,
        ],
    };
    let mut pointer = std::ptr::null_mut();
    // KF_FLAG_DONT_VERIFY: only resolve the known folder path. This never creates it.
    let status = unsafe { SHGetKnownFolderPath(&guid, 0x4000, std::ptr::null_mut(), &mut pointer) };
    if pointer.is_null() {
        return None;
    }
    let result = if status >= 0 {
        let mut len = 0;
        unsafe {
            while pointer.add(len).read() != 0 {
                len += 1;
            }
            Some(PathBuf::from(OsString::from_wide(
                std::slice::from_raw_parts(pointer, len),
            )))
        }
    } else {
        None
    };
    unsafe {
        CoTaskMemFree(pointer.cast());
    }
    result
}

fn rot13(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            'a'..='z' => (b'a' + (c as u8 - b'a' + 13) % 26) as char,
            'A'..='Z' => (b'A' + (c as u8 - b'A' + 13) % 26) as char,
            _ => c,
        })
        .collect()
}

// Drop old formats, zero timestamps and shell touches without focus evidence.
// A recent-shell-activity indicator is not definitive proof of a launch.
fn useful_filetime(data: &[u8], now: u64) -> Option<u64> {
    if data.len() != 72 {
        return None;
    }
    let milliseconds = u32::from_le_bytes(data[12..16].try_into().ok()?);
    let time = u64::from_le_bytes(data[60..68].try_into().ok()?);
    if milliseconds == 0 || time < FILETIME_UNIX || time > now {
        return None;
    }
    Some(time)
}

// Pure civil calendar conversion; UserAssist FILETIME is UTC.
fn filetime_display(time: u64) -> Option<String> {
    let seconds = time.checked_sub(FILETIME_UNIX)? / TICKS_SECOND;
    let days = i64::try_from(seconds / 86_400).ok()? + 719_468;
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if year > 9999 {
        return None;
    }
    let hour = seconds / 3600 % 24;
    let minute = seconds / 60 % 60;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC"
    ))
}

fn normalize_name(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn name_matches(value: &str, display_name: &str) -> bool {
    let value = normalize_name(value);
    let display_name = display_name.trim();
    let without_arch_label = display_name
        .rsplit_once(" (")
        .filter(|(_, tail)| {
            tail.ends_with(')')
                && ["x64", "x86", "64-bit", "32-bit", "arm64"]
                    .iter()
                    .any(|p| tail.to_ascii_lowercase().starts_with(p))
        })
        .map(|(head, _)| head)
        .unwrap_or(display_name);
    !value.is_empty() && value == normalize_name(without_arch_label)
}

fn canonical_dir(path: &Path) -> Option<PathBuf> {
    if !crate::windows::local_dos_path(path) || !path.is_dir() {
        return None;
    }
    let path = std::fs::canonicalize(path).ok()?;
    (path.parent().is_some() && path.is_dir()).then_some(path)
}

fn canonical_exe(path: &Path) -> Option<PathBuf> {
    if !crate::windows::local_dos_path(path)
        || !path.extension()?.to_str()?.eq_ignore_ascii_case("exe")
    {
        return None;
    }
    let path = std::fs::canonicalize(path).ok()?;
    if !path.is_file() || !path.extension()?.to_str()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    Some(path)
}

fn registered_icon(app: &AppEntry) -> Option<PathBuf> {
    let mut parts = app.id.splitn(3, ':');
    let root = match parts.next()? {
        "HKLM" => HKEY_LOCAL_MACHINE,
        "HKCU" => HKEY_CURRENT_USER,
        _ => return None,
    };
    let view = match parts.next()? {
        "32" => KEY_WOW64_32KEY,
        "64" => KEY_WOW64_64KEY,
        _ => return None,
    };
    let subkey = parts.next()?;
    if subkey.is_empty() || subkey.contains('\\') {
        return None;
    }
    let key = RegKey::predef(root)
        .open_subkey_with_flags(format!(r"{UNINSTALL}\{subkey}"), KEY_READ | view)
        .ok()?;
    if key.get_value::<String, _>("DisplayName").ok()? != app.name {
        return None;
    }
    let icon = key.get_value::<String, _>("DisplayIcon").ok()?;
    let icon = icon.trim();
    // DisplayIcon is path[,index], never a command. A path containing
    // commas without an icon index still remains a literal path.
    let path = icon
        .rsplit_once(',')
        .filter(|(_, index)| index.trim().parse::<i32>().is_ok())
        .map(|(path, _)| path.trim_end())
        .unwrap_or(icon);
    let path = path
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .unwrap_or(path);
    canonical_exe(Path::new(path))
}

struct Owner<'a> {
    app: &'a AppEntry,
    root: Option<PathBuf>,
    exact: Option<PathBuf>,
    root_specific: bool,
}

impl<'a> Owner<'a> {
    fn new(app: &'a AppEntry) -> Self {
        let root = app.install_location.as_deref().and_then(canonical_dir);
        let root_specific = root
            .as_deref()
            .and_then(Path::file_name)
            .and_then(OsStr::to_str)
            .is_some_and(|name| match app.kind {
                AppKind::Store => app
                    .id
                    .strip_prefix("Store:")
                    .is_some_and(|id| name.eq_ignore_ascii_case(id)),
                AppKind::Desktop => name_matches(name, &app.name),
            });
        let exact = if app.kind == AppKind::Desktop {
            registered_icon(app).filter(|path| {
                let Some(stem) = path.file_stem().and_then(OsStr::to_str) else {
                    return false;
                };
                !helper(stem)
                    && (name_matches(stem, &app.name)
                        || root.as_ref().is_some_and(|r| path.starts_with(r))
                        || app
                            .name
                            .split_ascii_whitespace()
                            .last()
                            .is_some_and(|word| {
                                normalize_name(word).chars().count() >= 4
                                    && name_matches(stem, word)
                            }))
            })
        } else {
            None
        };
        Self {
            app,
            root,
            exact,
            root_specific,
        }
    }
}

fn helper(value: &str) -> bool {
    let name = value.to_ascii_lowercase();
    [
        "unins",
        "uninstall",
        "setup",
        "install",
        "update",
        "helper",
        "crash",
        "service",
        "broker",
        "repair",
    ]
    .iter()
    .any(|word| name.contains(word))
}

fn matching_owner<'a>(owners: &'a [Owner<'a>], path: &Path) -> Option<&'a str> {
    let stem = path.file_stem()?.to_str()?;
    if helper(stem) {
        return None;
    }
    // Explicit duplicate path claims are ambiguous. A registered exact main
    // binary may be inside a parent publisher root but still names one app.
    let mut exact = owners
        .iter()
        .filter(|owner| owner.exact.as_deref() == Some(path));
    if let Some(owner) = exact.next() {
        return exact.next().is_none().then_some(owner.app.id.as_str());
    }
    // A root is usable only when it is app-specific and no other inventoried
    // installation root independently claims the same binary.
    let mut roots = owners.iter().filter(|owner| {
        owner
            .root
            .as_ref()
            .is_some_and(|root| path.starts_with(root))
    });
    let owner = roots.next()?;
    if roots.next().is_some() || !owner.root_specific {
        return None;
    }
    if owner.app.kind == AppKind::Desktop && !name_matches(stem, &owner.app.name) {
        return None;
    }
    Some(&owner.app.id)
}

fn session_id(process: u32) -> Option<u32> {
    let mut session = 0;
    let result = unsafe { ProcessIdToSessionId(process, &mut session) };
    (result != 0).then_some(session)
}

struct RunningImage {
    path: Option<PathBuf>,
    package: Option<String>,
    started: Option<u64>,
}

fn running_images(sdk_sid: &str) -> Option<Vec<RunningImage>> {
    let Some(session) = session_id(std::process::id()) else {
        return None;
    };
    let mut ids = vec![0_u32; 1024];
    let mut written = 0;
    loop {
        let bytes = (ids.len() * std::mem::size_of::<u32>()) as u32;
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut written) } == 0 {
            return None;
        }
        if written < bytes {
            ids.truncate(written as usize / std::mem::size_of::<u32>());
            break;
        }
        if ids.len() >= 131_072 {
            return None;
        }
        ids.resize(ids.len() * 2, 0);
    }
    let mut buf = vec![0_u16; 32_768];
    Some(
        ids.into_iter()
            .filter(|&id| id != 0 && id != std::process::id() && session_id(id) == Some(session))
            .filter_map(|id| {
                let handle = unsafe { OpenProcess(0x1000, 0, id) }; // PROCESS_QUERY_LIMITED_INFORMATION
                if handle.is_null() {
                    return None;
                }
                let handle = Handle(handle);
                if process_sid(handle.0).as_deref() != Some(sdk_sid) {
                    return None;
                }
                let mut len = buf.len() as u32;
                let status =
                    unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut len) };
                if session_id(id) != Some(session) {
                    return None;
                }
                let path = if status != 0 && len > 0 && (len as usize) < buf.len() {
                    canonical_exe(Path::new(&OsString::from_wide(&buf[..len as usize])))
                } else {
                    None
                };
                // SDK package identity is stronger than guessing from the
                // WindowsApps directory (which may not allow a direct file read).
                let mut package_len = 256;
                let mut package_buf = [0_u16; 256];
                let package_status = unsafe {
                    GetPackageFullName(handle.0, &mut package_len, package_buf.as_mut_ptr())
                };
                let package = if package_status == 0 && package_len > 1 && package_len <= 256 {
                    String::from_utf16(&package_buf[..package_len as usize - 1]).ok()
                } else {
                    None
                };
                if path.is_none() && package.is_none() {
                    return None;
                }
                let (mut creation, mut exit, mut kernel, mut user) = (
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                );
                let started = (unsafe {
                    GetProcessTimes(handle.0, &mut creation, &mut exit, &mut kernel, &mut user)
                } != 0)
                    .then(|| {
                        (u64::from(creation.dwHighDateTime) << 32)
                            | u64::from(creation.dwLowDateTime)
                    });
                Some(RunningImage {
                    path,
                    package,
                    started,
                })
            })
            .collect(),
    )
}

/// Native process snapshot for destructive operations; use OS executable paths
/// rather than names, UI state, or usage history.
pub(crate) fn running_in_folder(folder: &Path) -> Option<bool> {
    let sid = process_sid(unsafe { GetCurrentProcess() })?;
    let canonical_folder = folder.to_string_lossy().to_lowercase();
    let with_separator = format!("{}\\", canonical_folder.trim_end_matches('\\'));
    Some(running_images(&sid)?.iter().any(|image| {
        image.path.as_ref().is_some_and(|path| {
            path.to_string_lossy()
                .to_lowercase()
                .starts_with(&with_separator)
        })
    }))
}

fn history_path(decoded: &str, bases: &mut HashMap<String, Option<PathBuf>>) -> Option<PathBuf> {
    if let Some((id, tail)) = decoded.strip_prefix('{').and_then(|s| s.split_once("}\\"))
        && !tail.is_empty()
        && !tail.starts_with(['\\', '/'])
    {
        let root = bases
            .entry(id.to_ascii_uppercase())
            .or_insert_with(|| known_history_folder(id))
            .as_ref()?;
        return Some(root.join(tail));
    }
    Some(PathBuf::from(decoded))
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
}
fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// MS-SHLLINK LinkInfo local path only. Does not resolve, launch, or
/// traverse a shortcut chain, network link, Shell namespace or application arguments.
fn local_link_target(data: &[u8]) -> Option<PathBuf> {
    const CLASS_ID: [u8; 16] = [1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70];
    if read_u32(data, 0)? != 0x4c || data.get(4..20)? != CLASS_ID {
        return None;
    }
    let flags = read_u32(data, 20)?;
    if flags & 2 == 0 {
        return None;
    }
    let mut offset = 0x4c;
    if flags & 1 != 0 {
        offset += 2 + usize::from(read_u16(data, offset)?);
    }
    let size = usize::try_from(read_u32(data, offset)?).ok()?;
    let info = data.get(offset..offset.checked_add(size)?)?;
    let header = usize::try_from(read_u32(info, 4)?).ok()?;
    if header < 0x1c || header > size || read_u32(info, 8)? != 1 {
        return None;
    }
    let string = |ansi, unicode| -> Option<String> {
        let u = if header >= 0x24 {
            read_u32(info, unicode)? as usize
        } else {
            0
        };
        if u != 0 {
            if u < header {
                return None;
            }
            let mut buf = Vec::new();
            for w in info.get(u..)?.chunks_exact(2) {
                let c = u16::from_le_bytes([w[0], w[1]]);
                if c == 0 {
                    return String::from_utf16(&buf).ok();
                }
                buf.push(c);
            }
            None
        } else {
            let a = read_u32(info, ansi)? as usize;
            if a < header {
                return None;
            }
            let value = info
                .get(a..)?
                .split_inclusive(|&b| b == 0)
                .next()?
                .strip_suffix(&[0])?;
            if !value.is_ascii() {
                return None;
            }
            String::from_utf8(value.to_vec()).ok()
        }
    };
    let base = PathBuf::from(string(16, 28)?);
    if base
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Some(base);
    }
    let suffix = PathBuf::from(string(24, 32)?);
    if suffix
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(base.join(suffix))
}

fn shortcut_exe(path: &Path) -> Option<PathBuf> {
    if !crate::windows::local_dos_path(path)
        || !path.extension()?.to_str()?.eq_ignore_ascii_case("lnk")
    {
        return None;
    }
    let path = std::fs::canonicalize(path).ok()?;
    // The normalized namespace must still be a local disk, never UNC.
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return None;
    }
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() < 76 || meta.len() > 256 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(256 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    canonical_exe(&local_link_target(&bytes)?)
}

pub(crate) fn size_shortcut_targets(names: &[&str]) -> Vec<PathBuf> {
    use crate::windows::{fixed_local_drive, real_directory};

    fn collect(
        dir: &Path,
        names: &[&str],
        depth: usize,
        budget: &mut usize,
        out: &mut Vec<PathBuf>,
    ) {
        if !fixed_local_drive(dir) || !real_directory(dir) || *budget == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth > 0 {
                collect(&path, names, depth - 1, budget, out);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| names.iter().any(|name| stem.eq_ignore_ascii_case(name)))
                && let Some(link) = crate::app_icon::checked_file(&path.to_string_lossy(), &["lnk"])
                && let Some(target) = shortcut_exe(&link)
                && let Some(target) = target.to_str()
            {
                out.push(PathBuf::from(
                    target.strip_prefix(r"\\?\").unwrap_or(target),
                ));
            }
        }
    }

    let mut found = Vec::new();
    for id in [
        "A77F5D77-2E2B-44C3-A6A2-ABA601054A51",
        "0139D44E-6AFE-49F2-8690-3DAFCAE6FFB8",
        "B4BFCC3A-DB2C-424C-B029-7FE99A87C641",
        "C4AA340D-F20F-4863-AFEF-F87EF2E6BA25",
    ] {
        if let Some(folder) = known_history_folder(id) {
            collect(&folder, names, 2, &mut 1024, &mut found);
        }
    }
    found
}

fn now_filetime() -> Option<u64> {
    let clock = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(
        FILETIME_UNIX
            .saturating_add(clock.as_secs().saturating_mul(TICKS_SECOND))
            .saturating_add(u64::from(clock.subsec_nanos()) / 100),
    )
}

type Evidence = (u64, &'static str);

#[derive(Default)]
struct History {
    paths: HashMap<PathBuf, Evidence>,
    aumids: HashMap<String, Evidence>,
}

fn history() -> History {
    let mut result = History::default();
    let Some(now) = now_filetime() else {
        return result;
    };
    let mut bases = HashMap::new();
    for (branch, shortcut, source) in [
        (USER_ASSIST, false, HISTORY_SOURCE),
        (USER_ASSIST_LINKS, true, SHORTCUT_SOURCE),
    ] {
        let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(branch, KEY_READ)
        else {
            continue;
        };
        for (name, value) in key.enum_values().take(32768).filter_map(Result::ok) {
            if value.vtype != REG_BINARY {
                continue;
            }
            let Some(time) = useful_filetime(&value.bytes, now) else {
                continue;
            };
            let decoded = rot13(&name);
            if !shortcut && app_user_model_family(&decoded).is_some() {
                result
                    .aumids
                    .entry(decoded.to_ascii_lowercase())
                    .and_modify(|prior| {
                        if time > prior.0 {
                            *prior = (time, source)
                        }
                    })
                    .or_insert((time, source));
                continue;
            }
            let Some(path) = history_path(&decoded, &mut bases) else {
                continue;
            };
            let path = if shortcut {
                shortcut_exe(&path)
            } else {
                canonical_exe(&path)
            };
            let Some(path) = path else {
                continue;
            };
            result
                .paths
                .entry(path)
                .and_modify(|prior: &mut Evidence| {
                    if time > prior.0 {
                        *prior = (time, source)
                    }
                })
                .or_insert((time, source));
        }
    }
    result
}

fn update_evidence<'a>(latest: &mut HashMap<&'a str, Evidence>, id: &'a str, evidence: Evidence) {
    // Preserve evidence with a recorded Shell focus signal even if a more
    // recent current-process start or BAM background run also exists.
    let rank = |e: Evidence| (matches!(e.1, HISTORY_SOURCE | SHORTCUT_SOURCE), e.0);
    latest
        .entry(id)
        .and_modify(|prior| {
            if rank(evidence) > rank(*prior) {
                *prior = evidence;
            }
        })
        .or_insert(evidence);
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        category: u32,
        output: *mut c_void,
        size: u32,
        required: *mut u32,
    ) -> i32;
    fn ConvertSidToStringSidW(sid: *mut c_void, display: *mut *mut u16) -> i32;
}

fn process_sid(process: *mut c_void) -> Option<String> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, 0x8, &mut token) } == 0 || token.is_null() {
        return None;
    }
    let token = Handle(token);
    let mut needed = 0;
    unsafe {
        GetTokenInformation(token.0, 1, std::ptr::null_mut(), 0, &mut needed);
    }
    if needed < std::mem::size_of::<usize>() as u32 || needed > 4096 {
        return None;
    }
    let mut buffer = vec![0_usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token.0, 1, buffer.as_mut_ptr().cast(), needed, &mut needed) }
        == 0
    {
        return None;
    }
    // TOKEN_USER starts with SID_AND_ATTRIBUTES, whose first member is PSID.
    let sid = buffer[0] as *mut c_void;
    if sid.is_null() {
        return None;
    }
    let mut text = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
        return None;
    }
    let mut len = 0;
    while len < 192 && unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    let value = (len < 192)
        .then(|| unsafe { String::from_utf16(std::slice::from_raw_parts(text, len)).ok() })
        .flatten();
    unsafe {
        LocalFree(text.cast());
    }
    value.filter(|s| {
        s.starts_with("S-1-")
            && s.len() > 4
            && s[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-')
    })
}

fn dos_devices() -> Vec<(String, char)> {
    let mut result = Vec::new();
    let drives = unsafe { GetLogicalDrives() };
    let mut buffer = [0_u16; 4096];
    for i in 0..26 {
        if drives & (1 << i) == 0 {
            continue;
        }
        let letter = u16::from(b'A') + i as u16;
        let input = [letter, u16::from(b':'), 0];
        let count =
            unsafe { QueryDosDeviceW(input.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) }
                as usize;
        if count == 0 || count > buffer.len() {
            continue;
        }
        let len = buffer[..count]
            .iter()
            .position(|&v| v == 0)
            .unwrap_or(count);
        let Ok(prefix) = String::from_utf16(&buffer[..len]) else {
            continue;
        };
        if prefix
            .strip_prefix(r"\Device\HarddiskVolume")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            result.push((prefix, char::from_u32(u32::from(letter)).unwrap_or('C')));
        }
    }
    result
}

fn bam_dos_path(name: &str, devices: &[(String, char)]) -> Option<PathBuf> {
    let name = name.strip_prefix(r"\??\").unwrap_or(name);
    if crate::windows::local_dos_path(Path::new(name)) {
        return Some(PathBuf::from(name));
    }
    let (kind, suffix) = name.strip_prefix('\\')?.split_once('\\')?;
    if !kind.eq_ignore_ascii_case("Device") {
        return None;
    }
    let (identity, relative) = suffix.split_once('\\')?;
    let prefix = format!(r"\Device\{identity}");
    let mut matches = devices
        .iter()
        .filter(|(device, _)| device.eq_ignore_ascii_case(&prefix));
    let (_, drive) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let candidate = PathBuf::from(format!(r"{drive}:\{relative}"));
    crate::windows::local_dos_path(&candidate).then_some(candidate)
}

fn package_family(full_name: &str) -> Option<String> {
    let chunks: Vec<_> = full_name.split('_').collect();
    let [name, _, _, _, publisher] = chunks.as_slice() else {
        return None;
    };
    if name.is_empty() || publisher.len() != 13 {
        return None;
    }
    Some(format!("{name}_{publisher}"))
}

fn app_user_model_family(id: &str) -> Option<&str> {
    let (family, app) = id.split_once('!')?;
    let (name, publisher) = family.rsplit_once('_')?;
    if name.is_empty()
        || publisher.len() != 13
        || app.is_empty()
        || app.len() > 64
        || name.len() > 50
    {
        return None;
    }
    if !name
        .bytes()
        .chain(app.bytes())
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        || !publisher.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(family)
}

fn family_id<'a>(owners: &'a [Owner<'a>], family: &str) -> Option<&'a str> {
    let mut matches = owners.iter().filter_map(|owner| {
        let id = owner.app.id.as_str();
        let registered_family = package_family(id.strip_prefix("Store:")?)?;
        registered_family.eq_ignore_ascii_case(family).then_some(id)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn authoritative_aumids() -> Option<Vec<String>> {
    // Current user's Start catalog only. Do not infer an AUMID from a title or
    // from the portion of a package name that precedes its publisher.
    let output = crate::windows::powershell(
        r"$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $ids=[string[]]@(Get-StartApps | Select-Object -ExpandProperty AppID); ConvertTo-Json -InputObject $ids -Compress",
    ).ok()?;
    serde_json::from_str(&output).ok()
}

fn apply_aumid_history<'a>(
    owners: &'a [Owner<'a>],
    latest: &mut HashMap<&'a str, Evidence>,
    aumids: HashMap<String, Evidence>,
) {
    if aumids.is_empty() {
        return;
    }
    let Some(registered) = authoritative_aumids() else {
        return;
    };
    for aumid in registered.into_iter().take(32_768) {
        let Some(family) = app_user_model_family(&aumid) else {
            continue;
        };
        let Some(evidence) = aumids.get(&aumid.to_ascii_lowercase()) else {
            continue;
        };
        if let Some(id) = family_id(owners, family) {
            update_evidence(latest, id, *evidence);
        }
    }
}

fn bam_timestamp(bytes: &[u8], now: u64) -> Option<u64> {
    if bytes.len() != 24 {
        return None;
    }
    let time = u64::from_le_bytes(bytes[..8].try_into().ok()?);
    (FILETIME_UNIX..=now).contains(&time).then_some(time)
}

fn apply_bam<'a>(
    owners: &'a [Owner<'a>],
    latest: &mut HashMap<&'a str, Evidence>,
    sdk_sid: &str,
    now: u64,
) {
    let devices = dos_devices();
    let mut fallback = HashMap::new();
    // Per-user service artifacts only. No account enumeration, elevation,
    // agents, application launches, persistence or process manipulation.
    for branch in [
        r"SYSTEM\CurrentControlSet\Services\bam\State\UserSettings",
        r"SYSTEM\CurrentControlSet\Services\bam\UserSettings",
    ] {
        let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(format!(r"{branch}\{sdk_sid}"), KEY_READ)
        else {
            continue;
        };
        for (name, value) in key.enum_values().take(16_384).filter_map(Result::ok) {
            if value.vtype != REG_BINARY {
                continue;
            }
            let Some(time) = bam_timestamp(&value.bytes, now) else {
                continue;
            };
            let id = bam_dos_path(&name, &devices)
                .and_then(|p| canonical_exe(&p))
                .and_then(|p| matching_owner(owners, &p))
                .or_else(|| {
                    if name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                    {
                        family_id(owners, &name)
                    } else {
                        None
                    }
                });
            if let Some(id) = id
                && latest
                    .get(id)
                    .is_none_or(|existing| existing.1 == PROCESS_SOURCE)
            {
                update_evidence(&mut fallback, id, (time, BAM_SOURCE));
            }
        }
    }
    // A process start may be background too. Keep known history from the
    // foreground-oriented Shell source, but allow a newer BAM timestamp to
    // replace a currently running process's older startup fallback.
    for (id, evidence) in fallback {
        update_evidence(latest, id, evidence);
    }
}

pub fn annotate(apps: &[AppEntry]) -> HashMap<String, Usage> {
    let owners: Vec<_> = apps.iter().map(Owner::new).collect();
    let mut result = HashMap::<String, Usage>::new();
    let mut latest = HashMap::<&str, Evidence>::new();
    let now = now_filetime().unwrap_or(0);
    let sdk_sid = process_sid(unsafe { GetCurrentProcess() });
    for running in sdk_sid
        .as_deref()
        .and_then(running_images)
        .unwrap_or_default()
    {
        let id = if let Some(package) = running.package {
            let mut matches = apps.iter().filter(|entry| {
                entry.kind == AppKind::Store
                    && entry
                        .id
                        .strip_prefix("Store:")
                        .is_some_and(|full_name| full_name.eq_ignore_ascii_case(&package))
            });
            let first = matches.next();
            if matches.next().is_none() {
                first.map(|entry| entry.id.as_str())
            } else {
                None
            }
        } else {
            running
                .path
                .as_ref()
                .and_then(|path| matching_owner(&owners, path))
        };
        if let Some(id) = id {
            result.entry(id.to_owned()).or_default().running = true;
            if let Some(started) = running
                .started
                .filter(|&t| (FILETIME_UNIX..=now).contains(&t))
            {
                update_evidence(&mut latest, id, (started, PROCESS_SOURCE));
            }
        }
    }
    let history = history();
    for (path, evidence) in history.paths {
        if let Some(id) = matching_owner(&owners, &path) {
            update_evidence(&mut latest, id, evidence);
        }
    }
    apply_aumid_history(&owners, &mut latest, history.aumids);
    if let Some(sid) = sdk_sid.as_deref() {
        apply_bam(&owners, &mut latest, sid, now);
    }
    for (id, (time, source)) in latest {
        if let Some(time) = filetime_display(time) {
            let usage = result.entry(id.to_owned()).or_default();
            usage.last_used = Some(time);
            usage.source = Some(source);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: name.into(),
            kind: AppKind::Desktop,
            publisher: String::new(),
            version: String::new(),
            install_date: String::new(),
            size_kib: None,
            size_from_steam_manifest: false,
            install_location: None,
            uninstall: None,
        }
    }
    #[test]
    fn user_assist_requires_strict_shape_and_focus() {
        let mut bytes = [0_u8; 72];
        let time = FILETIME_UNIX + 100;
        bytes[60..68].copy_from_slice(&time.to_le_bytes());
        assert_eq!(useful_filetime(&bytes, time), None);
        bytes[12..16].copy_from_slice(&1_u32.to_le_bytes());
        assert_eq!(useful_filetime(&bytes, time), Some(time));
        assert_eq!(useful_filetime(&bytes, time - 1), None);
        assert_eq!(useful_filetime(&bytes[..71], time), None);
        assert_eq!(rot13(r"P:\Ncc\ncc.rkr"), r"C:\App\app.exe");
    }
    #[test]
    fn utc_converts_calendar_and_fraction() {
        assert_eq!(
            filetime_display(FILETIME_UNIX).as_deref(),
            Some("1970-01-01 00:00 UTC")
        );
        let leap = FILETIME_UNIX + 1_709_210_700 * TICKS_SECOND + 100;
        assert_eq!(
            filetime_display(leap).as_deref(),
            Some("2024-02-29 12:45 UTC")
        );
    }
    #[test]
    fn shortcut_uses_only_a_local_target_and_rejects_truncated_or_network_records() {
        let mut data = vec![0; 0x4c + 0x1c];
        data[..4].copy_from_slice(&0x4c_u32.to_le_bytes());
        data[4..20].copy_from_slice(&[1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70]);
        data[20..24].copy_from_slice(&2_u32.to_le_bytes());
        let info = 0x4c;
        data[info + 4..info + 8].copy_from_slice(&0x1c_u32.to_le_bytes());
        data[info + 8..info + 12].copy_from_slice(&1_u32.to_le_bytes());
        data[info + 16..info + 20].copy_from_slice(&0x1c_u32.to_le_bytes());
        data.extend_from_slice(b"C:\\Apps\\demo.exe\0");
        let size = (data.len() - info) as u32;
        data[info..info + 4].copy_from_slice(&size.to_le_bytes());
        assert_eq!(
            local_link_target(&data).as_deref(),
            Some(Path::new(r"C:\Apps\demo.exe"))
        );
        assert!(local_link_target(&data[..data.len() - 1]).is_none());
        data[info + 8..info + 12].copy_from_slice(&2_u32.to_le_bytes());
        assert!(local_link_target(&data).is_none());
    }

    #[test]
    fn package_history_requires_a_complete_known_aumid_and_unambiguous_family() {
        let id = "Vendor.Test_1.52.0.0_x64__abcdef1234567";
        let family = "Vendor.Test_abcdef1234567";
        assert_eq!(package_family(id).as_deref(), Some(family));
        assert_eq!(
            app_user_model_family("Vendor.Test_abcdef1234567!Editor"),
            Some(family)
        );
        assert!(app_user_model_family("Vendor.Test!Editor").is_none());
        assert!(app_user_model_family("Vendor.Test_abcdef1234567!Editor/Other").is_none());
    }

    #[test]
    fn bam_evidence_is_time_bounded_and_does_not_override_shell_focus() {
        let mut record = [0; 24];
        let now = FILETIME_UNIX + 100;
        record[..8].copy_from_slice(&(now - 1).to_le_bytes());
        assert_eq!(bam_timestamp(&record, now), Some(now - 1));
        assert_eq!(bam_timestamp(&record, now - 2), None);
        assert_eq!(bam_timestamp(&record[..23], now), None);
        let mut evidence = HashMap::new();
        update_evidence(&mut evidence, "app", (now, PROCESS_SOURCE));
        update_evidence(&mut evidence, "app", (now - 10, HISTORY_SOURCE));
        update_evidence(&mut evidence, "app", (now + 10, BAM_SOURCE));
        assert_eq!(evidence.get("app"), Some(&(now - 10, HISTORY_SOURCE)));
    }

    #[test]
    fn bam_maps_only_unambiguous_local_device_paths() {
        let aliases = vec![(r"\Device\HarddiskVolume3".to_owned(), 'C')];
        assert_eq!(
            bam_dos_path(r"\Device\HarddiskVolume3\Vendor\test.exe", &aliases).as_deref(),
            Some(Path::new(r"C:\Vendor\test.exe"))
        );
        assert!(bam_dos_path(r"\Device\HarddiskVolume33\Vendor\test.exe", &aliases).is_none());
        let duplicate = [aliases[0].clone(), (aliases[0].0.clone(), 'D')];
        assert!(bam_dos_path(r"\Device\HarddiskVolume3\Vendor\test.exe", &duplicate).is_none());
    }

    #[test]
    fn root_does_not_guess_and_ambiguous_paths_are_rejected() {
        let a = app("a", "Example App");
        let b = app("b", "Other");
        let root = PathBuf::from(r"C:\Apps\Example App");
        let main = root.join("ExampleApp.exe");
        let owner = Owner {
            app: &a,
            root: Some(root.clone()),
            exact: None,
            root_specific: true,
        };
        let conflict = Owner {
            app: &b,
            root: Some(root.clone()),
            exact: None,
            root_specific: false,
        };
        assert_eq!(
            matching_owner(std::slice::from_ref(&owner), &main),
            Some("a")
        );
        assert_eq!(
            matching_owner(std::slice::from_ref(&owner), &root.join("uninstall.exe")),
            None
        );
        assert_eq!(
            matching_owner(std::slice::from_ref(&owner), &root.join("server.exe")),
            None
        );
        assert_eq!(matching_owner(&[owner, conflict], &main), None);
    }
}
