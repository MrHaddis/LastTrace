use crate::inventory::{self, App, Kind, Root};
use std::{
    collections::HashSet,
    ffi::{CStr, CString, c_char, c_void},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

type Object = *mut c_void;
type Selector = *mut c_void;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Object;
    fn sel_registerName(name: *const c_char) -> Selector;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

macro_rules! msg {
    ($result:ty, $target:expr, $sel:literal $(, $ty:ty => $arg:expr)* $(,)?) => {{
        let send: unsafe extern "C" fn(Object, Selector $(, $ty)*) -> $result =
            unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
        let target: Object = $target;
        let selector = unsafe { sel_registerName(concat!($sel, "\0").as_ptr().cast()) };
        unsafe { send(target, selector $(, $arg)*) }
    }};
}

fn class(name: &CStr) -> Object {
    unsafe { objc_getClass(name.as_ptr()) }
}

struct Pool(*mut c_void);
impl Pool {
    fn new() -> Self {
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}

fn string(s: &str) -> Option<Object> {
    let s = CString::new(s).ok()?;
    let object =
        msg!(Object, class(c"NSString"), "stringWithUTF8String:", *const c_char => s.as_ptr());
    (!object.is_null()).then_some(object)
}

fn rust_string(object: Object) -> Option<String> {
    if object.is_null() {
        return None;
    }
    let bytes = msg!(*const c_char, object, "UTF8String");
    if bytes.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(bytes) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

pub fn home() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("HOME")?);
    inventory::exact_path(&path).then_some(path)
}

pub fn computer_name() -> Option<String> {
    command_text("/usr/sbin/scutil", &["--get", "ComputerName"])
        .or_else(|| command_text("/bin/hostname", &[]))
}

pub fn allows_motion() -> bool {
    static ALLOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOW.get_or_init(|| {
        let _pool = Pool::new();
        let workspace = msg!(Object, class(c"NSWorkspace"), "sharedWorkspace");
        !workspace.is_null() && msg!(i8, workspace, "accessibilityDisplayShouldReduceMotion") == 0
    })
}

pub fn chinese() -> bool {
    let _pool = Pool::new();
    let languages = msg!(Object, class(c"NSLocale"), "preferredLanguages");
    rust_string(msg!(Object, languages, "firstObject"))
        .is_some_and(|lang| lang.to_ascii_lowercase().starts_with("zh"))
}

pub fn command_text(program: &str, arguments: &[&str]) -> Option<String> {
    let result = Command::new(program).args(arguments).output().ok()?;
    let text = std::str::from_utf8(&result.stdout).ok()?.trim();
    (result.status.success() && !text.is_empty()).then(|| text.to_owned())
}

fn roots() -> Vec<Root> {
    let mut roots = vec![
        Root {
            path: "/Applications".into(),
            removable: true,
        },
        Root {
            path: "/System/Applications".into(),
            removable: false,
        },
        Root {
            path: "/System/Library/CoreServices/Applications".into(),
            removable: false,
        },
    ];
    if let Some(path) = home() {
        roots.push(Root {
            path: path.join("Applications"),
            removable: true,
        });
    }
    roots
}

fn running() -> Option<HashSet<PathBuf>> {
    let _pool = Pool::new();
    let workspace = msg!(Object, class(c"NSWorkspace"), "sharedWorkspace");
    let apps = msg!(Object, workspace, "runningApplications");
    if apps.is_null() {
        return None;
    }
    let count = msg!(usize, apps, "count");
    Some(
        (0..count)
            .filter_map(|i| {
                let app = msg!(Object, apps, "objectAtIndex:", usize => i);
                let url = msg!(Object, app, "bundleURL");
                let path = rust_string(msg!(Object, url, "path"))?;
                let path = PathBuf::from(path);
                Some(path.canonicalize().unwrap_or(path))
            })
            .collect(),
    )
}

fn inspect(path: PathBuf, removable: bool, running: &HashSet<PathBuf>) -> Option<App> {
    let _pool = Pool::new();
    let plist = path.join("Contents/Info.plist");
    let plist = string(plist.to_str()?)?;
    let url = msg!(Object, class(c"NSURL"), "fileURLWithPath:", Object => plist);
    let metadata =
        msg!(Object, class(c"NSDictionary"), "dictionaryWithContentsOfURL:", Object => url);
    if metadata.is_null() {
        return None;
    }
    let get = |key: &str| {
        let key = string(key)?;
        let value = msg!(Object, metadata, "objectForKey:", Object => key);
        if msg!(i8, value, "isKindOfClass:", Object => class(c"NSString")) == 0 {
            return None;
        }
        rust_string(value).filter(|v| !v.trim().is_empty())
    };
    let bundle_id = get("CFBundleIdentifier").filter(|id| inventory::valid_id(id))?;
    if get("CFBundlePackageType").is_some_and(|kind| kind != "APPL") {
        return None;
    }
    let protected = !removable || bundle_id.to_ascii_lowercase().starts_with("com.apple.");
    let kind = if protected {
        Kind::Protected
    } else if path.join("Contents/_MASReceipt/receipt").is_file() {
        Kind::Store
    } else {
        Kind::Desktop
    };
    Some(App {
        running: running.contains(&path),
        size: None,
        created: fs::metadata(&path).ok().and_then(|m| m.created().ok()),
        icon: get("CFBundleIconFile").and_then(|name| inventory::safe_icon(&path, &name)),
        bundle_id,
        name: get("CFBundleDisplayName")
            .or_else(|| get("CFBundleName"))
            .unwrap_or_else(|| {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }),
        version: get("CFBundleShortVersionString")
            .or_else(|| get("CFBundleVersion"))
            .unwrap_or_else(|| "—".into()),
        path,
        kind,
    })
}

pub fn scan() -> Vec<App> {
    let running = running().unwrap_or_default();
    inventory::candidates(&roots())
        .into_iter()
        .filter_map(|(path, removable)| inspect(path, removable, &running))
        .collect()
}

pub fn live_bundle_ids() -> Option<HashSet<String>> {
    let apps = roots();
    let mut paths: HashSet<_> = inventory::checked_candidates(&apps)?
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    let running = running()?;
    paths.extend(running.iter().filter(|p| inventory::app_path(p)).cloned());
    // A malformed bundle or unreadable plist might be an independent copy;
    // err on the side of not claiming app data is unshared.
    paths
        .into_iter()
        .map(|p| inspect(p, false, &running).map(|app| app.bundle_id))
        .collect()
}

pub fn date(value: std::time::SystemTime) -> Option<String> {
    let seconds = value
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs()
        .to_string();
    command_text("/bin/date", &["-r", &seconds, "+%Y/%m/%d"])
}

pub fn reveal(path: &Path) -> Result<(), String> {
    if !inventory::exact_path(path) {
        return Err("Path changed or is no longer accessible.".into());
    }
    let result = Command::new("/usr/bin/open").arg("-R").arg(path).output();
    match result {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(error) => Err(error.to_string()),
    }
}

// Native Finder-compatible Trash. This never substitutes recursive deletion,
// permanent unlink, AppleScript/Automation, or elevation for Trash failures.
fn trash(path: &Path) -> Result<(), String> {
    if !inventory::exact_path(path) {
        return Err("Path changed or is no longer accessible.".into());
    }
    let _pool = Pool::new();
    let path = path
        .to_str()
        .and_then(string)
        .ok_or("The path cannot be represented by Foundation.")?;
    let url = msg!(Object, class(c"NSURL"), "fileURLWithPath:", Object => path);
    let manager = msg!(Object, class(c"NSFileManager"), "defaultManager");
    let mut error: Object = std::ptr::null_mut();
    let ok = msg!(i8, manager, "trashItemAtURL:resultingItemURL:error:",
        Object => url,
        *mut Object => std::ptr::null_mut(),
        *mut Object => &mut error);
    if ok != 0 {
        Ok(())
    } else {
        Err(rust_string(msg!(Object, error, "localizedDescription"))
            .unwrap_or_else(|| "macOS refused to move the item to Trash.".into()))
    }
}

pub fn trash_app(app: &App) -> Result<(), String> {
    if app.kind == Kind::Protected || !inventory::removable_path(&app.path, &roots()) {
        return Err("The selected app is protected or its path is no longer eligible.".into());
    }
    let running = running().ok_or("Running applications could not be checked.")?;
    let live = inspect(app.path.clone(), true, &running)
        .ok_or("The selected application can no longer be verified.")?;
    if live.kind == Kind::Protected || live.bundle_id != app.bundle_id || live.running {
        return Err("The app changed, is protected, or is currently running.".into());
    }
    trash(&app.path)?;
    match fs::symlink_metadata(&app.path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Could not verify the original application path: {e}"
        )),
        Ok(_) => Err("The application still exists at its original path.".into()),
    }
}

pub fn trash_residual(id: &str, path: &Path) -> Result<(), String> {
    let home = home().ok_or("The home directory could not be verified.")?;
    if live_bundle_ids()
        .ok_or("Could not verify whether another copy of the app remains installed.")?
        .contains(id)
        || !inventory::residual_candidates(&home, id)
            .iter()
            .any(|p| p == path)
    {
        return Err(
            "The app is still present, or the selected file can no longer be verified.".into(),
        );
    }
    trash(path)
}

pub fn icon_png(path: &Path) -> Option<Vec<u8>> {
    let _pool = Pool::new();
    let path = string(path.to_str()?)?;
    let workspace = msg!(Object, class(c"NSWorkspace"), "sharedWorkspace");
    let icon = msg!(Object, workspace, "iconForFile:", Object => path);
    let tiff = msg!(Object, icon, "TIFFRepresentation");
    if tiff.is_null() {
        return None;
    }
    let bitmap = msg!(Object, class(c"NSBitmapImageRep"), "imageRepWithData:", Object => tiff);
    // NSBitmapImageFileTypePNG = 4.
    let settings = msg!(Object, class(c"NSDictionary"), "dictionary");
    let png =
        msg!(Object, bitmap, "representationUsingType:properties:", usize => 4, Object => settings);
    let length = msg!(usize, png, "length");
    let bytes = msg!(*const u8, png, "bytes");
    if bytes.is_null() || length == 0 || length > 8 * 1024 * 1024 {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_plist_reads_a_real_bundle_and_protects_apple_ids() {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lasttrace-native-plist-{}", std::process::id()));
        let sample = base.join("Sample.app");
        let plist = sample.join("Contents/Info.plist");
        fs::create_dir_all(plist.parent().unwrap()).unwrap();
        let write = |id: &str| {
            fs::write(
                &plist,
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Sample</string>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleShortVersionString</key><string>3.4</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>"#
                ),
            )
            .unwrap()
        };
        write("org.example.sample");
        let app = inspect(sample.clone(), true, &HashSet::new()).unwrap();
        assert_eq!(app.name, "Sample");
        assert_eq!(app.version, "3.4");
        assert_eq!(app.kind, Kind::Desktop);
        write("com.apple.sample");
        let protected = inspect(sample, true, &HashSet::new()).unwrap();
        assert_eq!(protected.kind, Kind::Protected);
        fs::remove_dir_all(base).unwrap();
    }
}
