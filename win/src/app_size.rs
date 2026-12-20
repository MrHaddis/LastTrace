//! Read-only, bounded estimates of logical size. Never used to decide what to delete.
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

#[path = "focused_size.rs"]
mod focused_size;

const PER_APP: usize = 300_000;
const MAX_DEPTH: usize = 64;

fn scan(root: &Path, remaining: &mut usize, keep_going: &impl Fn() -> bool) -> Option<u64> {
    scan_with_limits(
        root,
        remaining,
        keep_going,
        PER_APP,
        Duration::from_secs(8),
        &[],
    )
}

fn scan_with_limits(
    root: &Path,
    remaining: &mut usize,
    keep_going: &impl Fn() -> bool,
    per_app: usize,
    max_time: Duration,
    skip_roots: &[&str],
) -> Option<u64> {
    fn walk(
        dir: &Path,
        depth: usize,
        steps: &mut usize,
        remaining: &mut usize,
        keep_going: &impl Fn() -> bool,
        skip_roots: &[&str],
    ) -> Option<u64> {
        if depth >= MAX_DEPTH || !keep_going() {
            return None;
        }
        let meta = fs::symlink_metadata(dir).ok()?;
        if !meta.is_dir() || excluded(&meta) {
            return None;
        }
        let mut total = 0u64;
        for item in fs::read_dir(dir).ok()? {
            if !keep_going() {
                return None;
            }
            *steps = steps.checked_sub(1)?;
            *remaining = remaining.checked_sub(1)?;
            let item = item.ok()?;
            if depth == 0
                && item.file_name().to_str().is_some_and(|name| {
                    skip_roots
                        .iter()
                        .any(|root| name.eq_ignore_ascii_case(root))
                })
            {
                continue;
            }
            let path = item.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            if excluded(&meta) {
                continue;
            }
            let bytes = if meta.is_dir() {
                walk(&path, depth + 1, steps, remaining, keep_going, &[])?
            } else if meta.is_file() {
                meta.len()
            } else {
                0
            };
            total = total.checked_add(bytes)?;
        }
        Some(total)
    }
    let mut limit = per_app;
    let started = Instant::now();
    let bytes = walk(
        root,
        0,
        &mut limit,
        remaining,
        &|| keep_going() && started.elapsed() < max_time,
        skip_roots,
    )?;
    // Preserve tiny nonempty estimates, without rounding up each individual file.
    (bytes > 0).then(|| bytes.div_ceil(1024))
}

fn excluded(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points (symlinks, junctions, cloud placeholders) and offline files.
        if meta.file_attributes() & (0x400 | 0x1000) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

#[derive(Clone, Copy)]
pub(crate) enum Attribution {
    Independent,
    SharedCounted,
    SharedReference,
}

#[cfg(windows)]
pub fn estimate(
    apps: &[crate::core::AppEntry],
    keep_going: impl Fn() -> bool,
    mut report: impl FnMut(&str, u64, Attribution),
) {
    use crate::{core::AppKind, windows};

    // Launcher games can be much larger than ordinary applications. Give them
    // a separate bounded budget so inventory stays responsive and estimates
    // never silently report a partial directory measurement.
    let game_started = Instant::now();
    let game_budget = || keep_going() && game_started.elapsed() < Duration::from_secs(90);
    let game_dirs = crate::hoyo_size::game_dirs(apps, &game_budget);
    let game_keys: Vec<_> = game_dirs.values().filter_map(|dir| path_key(dir)).collect();
    let mut game_remaining = 3_000_000;
    let mut measured_games = std::collections::HashSet::new();
    for (id, root) in &game_dirs {
        if !game_budget() || game_remaining == 0 {
            break;
        }
        if let Some(kib) = scan_with_limits(
            root,
            &mut game_remaining,
            &game_budget,
            600_000,
            Duration::from_secs(30),
            &[],
        ) {
            report(id, kib, Attribution::Independent);
            measured_games.insert(id.as_str());
        }
    }

    let started = Instant::now();
    let keep_going = || keep_going() && started.elapsed() < Duration::from_secs(60);
    let mut remaining = 1_500_000;
    let products: Vec<_> = apps.iter().map(focused_product).collect();

    let paths: Vec<_> = apps
        .iter()
        .map(|a| a.install_location.as_deref().and_then(path_key))
        .collect();
    let roots: Vec<_> = apps
        .iter()
        .enumerate()
        .map(|(i, app)| {
            if !keep_going() {
                return None;
            }
            match app.kind {
                AppKind::Desktop => products[i]
                    .and_then(|product| focused_size::resolve(product, app))
                    .or_else(|| verified_desktop_root(app)),
                AppKind::Store => {
                    let dir = app.install_location.as_ref()?;
                    let leaf = dir.file_name()?.to_str()?;
                    let key = path_key(dir)?;
                    app.id
                        .strip_prefix("Store:")
                        .filter(|name| leaf.eq_ignore_ascii_case(name))
                        .filter(|_| !key.contains(r"\windows\systemapps\"))
                        .map(|_| dir.clone())
                }
            }
        })
        .collect();
    let root_keys: Vec<_> = roots
        .iter()
        .map(|root| root.as_deref().and_then(path_key))
        .collect();

    // These two TongDaXin registrations can describe the same physical
    // install. Only group identical established paths from the same product.
    let mut shared = std::collections::BTreeMap::<&str, Vec<usize>>::new();
    for (i, app) in apps.iter().enumerate() {
        if app.kind == AppKind::Desktop
            && is_tdx_family(&app.name, &app.publisher)
            && let Some(key) = paths[i].as_deref().or(root_keys[i].as_deref())
        {
            shared.entry(key).or_default().push(i);
        }
    }
    let mut shared_measured = std::collections::HashSet::new();
    for (key, members) in shared {
        if members.len() < 2
            || !keep_going()
            || members.iter().any(|&i| apps[i].size_kib.is_some())
            || !specific_desktop_dir(key)
            || game_keys.iter().any(|other| overlaps(key, other))
            || [&paths, &root_keys].into_iter().any(|known| {
                known.iter().enumerate().any(|(i, other)| {
                    !members.contains(&i)
                        && other.as_deref().is_some_and(|other| overlaps(key, other))
                })
            })
        {
            continue;
        }
        let Some(dir) = members.iter().find_map(|&i| {
            apps[i]
                .install_location
                .as_deref()
                .or(roots[i].as_deref())
                .filter(|path| path_key(path).as_deref() == Some(key))
        }) else {
            continue;
        };
        let anchored = members
            .iter()
            .any(|&i| root_keys[i].as_deref() == Some(key))
            || ["TdxW.exe", "TdxW64.exe", "Tdx.exe"].iter().any(|name| {
                dir.join(name)
                    .to_str()
                    .and_then(|file| crate::app_icon::checked_file(file, &["exe"]))
                    .is_some()
            });
        if !anchored || !windows::fixed_local_drive(dir) || !windows::real_directory(dir) {
            continue;
        }
        let Some(kib) = scan_with_limits(
            dir,
            &mut remaining,
            &keep_going,
            600_000,
            Duration::from_secs(20),
            &[],
        ) else {
            continue;
        };
        let primary = members
            .iter()
            .copied()
            .max_by_key(|&i| (version_priority(&apps[i].version), &apps[i].id))
            .unwrap();
        for i in members {
            let kind = if i == primary {
                Attribution::SharedCounted
            } else {
                Attribution::SharedReference
            };
            report(&apps[i].id, kib, kind);
            shared_measured.insert(i);
        }
    }

    let order = (0..apps.len())
        .filter(|&i| products[i].is_some())
        .chain((0..apps.len()).filter(|&i| products[i].is_none()));
    for i in order {
        let app = &apps[i];
        if remaining == 0 || !keep_going() {
            break;
        }
        if app.size_kib.is_some()
            || measured_games.contains(app.id.as_str())
            || shared_measured.contains(&i)
        {
            continue;
        }
        let (Some(dir), Some(key)) = (roots[i].as_deref(), root_keys[i].as_deref()) else {
            continue;
        };
        if game_keys.iter().any(|other| overlaps(key, other))
            || [&paths, &root_keys].into_iter().any(|known| {
                known.iter().enumerate().any(|(j, other)| {
                    i != j
                        && other.as_deref().is_some_and(|other| {
                            overlaps(key, other)
                                && !products[i]
                                    .is_some_and(|product| product.skips_nested(key, other))
                        })
                })
            })
        {
            continue;
        }
        if windows::fixed_local_drive(dir) && windows::real_directory(dir) {
            let size = match products[i] {
                Some(product) => match focused_size::valid_root(product, dir) {
                    Some(_) => scan_with_limits(
                        dir,
                        &mut remaining,
                        &keep_going,
                        600_000,
                        Duration::from_secs(25),
                        product.excluded_roots(),
                    ),
                    None if product != focused_size::Product::Steam => {
                        scan(dir, &mut remaining, &keep_going)
                    }
                    None => None,
                },
                None => scan(dir, &mut remaining, &keep_going),
            };
            if let Some(kib) = size {
                report(&app.id, kib, Attribution::Independent);
            }
        }
    }
}

#[cfg(any(windows, test))]
fn is_tdx_family(name: &str, publisher: &str) -> bool {
    matches!(
        name.trim(),
        "通达信金融终端" | "通达信金融终端64" | "通达信金融终端 64"
    ) && publisher.contains("财富趋势")
}

#[cfg(any(windows, test))]
fn version_priority(value: &str) -> Vec<u32> {
    value
        .split('.')
        .take(4)
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

#[cfg(windows)]
fn focused_product(app: &crate::core::AppEntry) -> Option<focused_size::Product> {
    if app.kind != crate::core::AppKind::Desktop || app.size_kib.is_some() {
        return None;
    }
    focused_size::Product::classify(&app.name, &app.publisher)
}

#[cfg(windows)]
pub(crate) fn supports_folder_measure(app: &crate::core::AppEntry) -> bool {
    focused_product(app).is_some()
}

#[cfg(windows)]
pub(crate) fn measure_chosen_folder(
    app: &crate::core::AppEntry,
    entries: &[crate::core::AppEntry],
) -> Result<Option<u64>, String> {
    use crate::windows;
    let message = |zh: &str, en: &str| {
        if crate::i18n::chinese() {
            zh.to_owned()
        } else {
            en.to_owned()
        }
    };
    let Some(product) = focused_product(app) else {
        return Ok(None);
    };
    // Fixed script. The selected path is data returned on stdout and is never
    // interpolated into PowerShell or used by any uninstall/cleanup path.
    let script = r#"
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$dlg = [System.Windows.Forms.FolderBrowserDialog]::new()
$dlg.Description = 'Select the application installation folder'
$dlg.ShowNewFolderButton = $false
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Write($dlg.SelectedPath)
}
$dlg.Dispose()
"#;
    let selected = windows::powershell(script)?;
    if selected.trim().is_empty() {
        return Ok(None);
    }
    let dir = Path::new(selected.trim());
    let Some(key) = focused_size::valid_root(product, dir) else {
        return Err(message(
            "所选目录里未找到此应用的程序文件。",
            "No matching application executable in the selected folder.",
        ));
    };
    if entries.iter().any(|other| {
        other.id != app.id
            && other
                .install_location
                .as_deref()
                .and_then(path_key)
                .is_some_and(|other| overlaps(&key, &other) && !product.skips_nested(&key, &other))
    }) {
        return Err(message(
            "该目录与其他应用共用，不能单独计量。",
            "The selected folder is shared with another app.",
        ));
    }
    scan_with_limits(
        dir,
        &mut 1_000_000,
        &|| true,
        1_000_000,
        Duration::from_secs(90),
        product.excluded_roots(),
    )
    .map(Some)
    .ok_or_else(|| {
        message(
            "目录扫描未完成，未显示不完整的大小。",
            "The folder scan did not finish. No partial size was reported.",
        )
    })
}

#[cfg(windows)]
fn verified_desktop_root(app: &crate::core::AppEntry) -> Option<std::path::PathBuf> {
    use crate::{app_icon, windows};
    let icon = app_icon::load_registered(app).map(|(path, _)| path);
    let uninstaller = verified_uninstaller_file(app);
    let icon_key = icon.as_deref().and_then(path_key);
    let uninstall_key = uninstaller.as_deref().and_then(path_key);

    if let Some(dir) = &app.install_location
        && let Some(key) = path_key(dir)
        && specific_desktop_dir(&key)
        && windows::real_directory(dir)
        && [icon_key.as_deref(), uninstall_key.as_deref()]
            .into_iter()
            .flatten()
            .any(|file| file_is_inside(file, &key))
    {
        return Some(dir.clone());
    }

    // Without an installer-provided location, require two independent local
    // files. Resolve only the actual uninstaller's direct parent, not an
    // arbitrary common ancestor or a folder inferred from a cached icon alone.
    let uninstaller = uninstaller?;
    let dir = uninstaller.parent()?;
    let key = path_key(dir)?;
    let icon = icon?;
    let icon_key = icon_key?;
    let uninstall_key = uninstall_key?;
    if !icon.extension()?.eq_ignore_ascii_case("exe")
        || !specific_desktop_dir(&key)
        || !independent_executables(&icon_key, &uninstall_key, &key)
    {
        return None;
    }
    Some(dir.to_path_buf())
}

#[cfg(windows)]
fn verified_uninstaller_file(app: &crate::core::AppEntry) -> Option<std::path::PathBuf> {
    use crate::{app_icon, core::UninstallSpec, windows};
    let UninstallSpec::Desktop(command) = app.uninstall.as_ref()? else {
        return None;
    };
    let command = command.trim_start();
    if command.starts_with('"') {
        let path = windows::registered_uninstaller_path(app)?;
        return app_icon::checked_file(path.to_str()?, &["exe"]);
    }
    // Some old installers register unquoted paths with spaces. Only use a
    // unique existing executable prefix as read-only evidence; do not change
    // how the application parses or executes uninstall commands.
    if command.len() > 32_768 {
        return None;
    }
    let mut matches = command
        .char_indices()
        .filter(|(_, c)| c.is_ascii_whitespace())
        .map(|(i, _)| i)
        .chain(std::iter::once(command.len()))
        .take(32)
        .filter_map(|end| {
            let file = command[..end].trim_end();
            if !file
                .get(file.len().saturating_sub(4)..)?
                .eq_ignore_ascii_case(".exe")
            {
                return None;
            }
            app_icon::checked_file(file, &["exe"])
        });
    let first = matches.next()?;
    matches.all(|other| first == other).then_some(first)
}

#[cfg(any(windows, test))]
fn specific_desktop_dir(key: &str) -> bool {
    let Some((_, relative)) = key.split_once(":\\") else {
        return false;
    };
    let parts: Vec<_> = relative.split('\\').collect();
    let Some(leaf) = parts.last() else {
        return false;
    };
    let first = parts[0];
    !matches!(
        first,
        "windows" | "$recycle.bin" | "system volume information"
    ) && !(first == "users" && parts.len() <= 2)
        && !parts.iter().any(|part| {
            matches!(
                *part,
                "desktop"
                    | "documents"
                    | "downloads"
                    | "pictures"
                    | "videos"
                    | "music"
                    | "temp"
                    | "tmp"
                    | "windowsapps"
                    | "onedrive"
                    | "common files"
            )
        })
        && !matches!(
            *leaf,
            "" | "program files"
                | "program files (x86)"
                | "programdata"
                | "programs"
                | "apps"
                | "applications"
                | "software"
                | "games"
                | "appdata"
                | "local"
                | "locallow"
                | "roaming"
                | "cache"
                | "packages"
                | "microsoft shared"
                | "windows kits"
                | "windows defender"
                | "系统工具"
                | "软件"
                | "应用"
                | "游戏"
        )
}

#[cfg(any(windows, test))]
fn overlaps(a: &str, b: &str) -> bool {
    a == b || below(a, b) || below(b, a)
}

#[cfg(any(windows, test))]
fn file_is_inside(file: &str, dir: &str) -> bool {
    below(file, dir)
}

#[cfg(any(windows, test))]
fn independent_executables(icon: &str, uninstall: &str, dir: &str) -> bool {
    icon != uninstall
        && icon
            .strip_prefix(dir)
            .and_then(|p| p.strip_prefix('\\'))
            .is_some_and(|relative| !relative.is_empty() && relative.split('\\').count() <= 3)
}

#[cfg(windows)]
fn path_key(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    let norm = raw.trim_end_matches('\\');
    (crate::windows::local_dos_path(path) && norm.len() > 2).then(|| norm.to_lowercase())
}

#[cfg(any(windows, test))]
fn below(child: &str, parent: &str) -> bool {
    child
        .strip_prefix(parent)
        .is_some_and(|s| s.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, path::PathBuf, time::SystemTime};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "lasttrace-size-{}-{:?}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn file(&self, path: &str, size: usize) {
            fs::File::create(self.0.join(path))
                .unwrap()
                .write_all(&vec![0; size])
                .unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sums_nested_files_once_per_path_then_rounds() {
        let f = Fixture::new();
        fs::create_dir(f.0.join("bin")).unwrap();
        f.file("a", 513);
        f.file("bin/b", 511);
        assert_eq!(scan(&f.0, &mut 100, &|| true), Some(1));
        f.file("c", 1);
        assert_eq!(scan(&f.0, &mut 100, &|| true), Some(2));
    }

    #[test]
    fn exhausted_cancelled_empty_or_missing_is_not_a_partial_estimate() {
        let f = Fixture::new();
        assert_eq!(scan(&f.0, &mut 100, &|| true), None);
        f.file("a", 2048);
        f.file("b", 1024);
        assert_eq!(scan(&f.0, &mut 1, &|| true), None);
        assert_eq!(scan(&f.0, &mut 100, &|| false), None);
        assert_eq!(scan(&f.0.join("missing"), &mut 100, &|| true), None);
    }

    #[cfg(unix)]
    #[test]
    fn skips_links_outside_and_does_not_measure_a_link_as_root() {
        let f = Fixture::new();
        let other = Fixture::new();
        f.file("a", 1536);
        other.file("not-mine", 4096);
        std::os::unix::fs::symlink(&other.0, f.0.join("link")).unwrap();
        std::os::unix::fs::symlink(other.0.join("not-mine"), f.0.join("file-link")).unwrap();
        assert_eq!(scan(&f.0, &mut 100, &|| true), Some(2));
        assert_eq!(scan(&f.0.join("link"), &mut 100, &|| true), None);
    }

    #[test]
    fn custom_locations_require_an_app_specific_folder() {
        assert!(specific_desktop_dir(r"d:\apps\jianying"));
        assert!(specific_desktop_dir(
            r"c:\users\someone\appdata\local\doubao"
        ));
        for path in [
            r"d:\",
            r"d:\apps",
            r"c:\users\someone",
            r"c:\windows\system32",
            r"c:\users\someone\downloads\bundle",
        ] {
            assert!(!specific_desktop_dir(path), "{path}");
        }
        assert!(overlaps(r"d:\apps\foo", r"d:\apps\foo\app-1"));
        assert!(!overlaps(r"d:\apps\foo", r"d:\apps\foobar"));
    }

    #[test]
    fn inferred_root_requires_two_separate_files_from_one_app_tree() {
        let root = r"d:\apps\doubao";
        let uninstall = r"d:\apps\doubao\uninstall.exe";
        assert!(independent_executables(
            r"d:\apps\doubao\app-2\doubao.exe",
            uninstall,
            root
        ));
        assert!(!independent_executables(uninstall, uninstall, root));
        assert!(!independent_executables(
            r"d:\apps\doubao-pro\doubao.exe",
            uninstall,
            root
        ));
        assert!(!file_is_inside(r"d:\apps\doubao-pro\doubao.exe", root));
    }

    #[test]
    fn steam_client_measurement_leaves_game_cache_and_user_data_out() {
        let fixture = Fixture::new();
        for name in ["SteamApps", "userdata", "depotcache", "steamapps-other"] {
            fs::create_dir(fixture.0.join(name)).unwrap();
            fixture.file(&format!("{name}/payload.bin"), 4096);
        }
        fixture.file("Steam.exe", 2048);
        assert_eq!(
            scan_with_limits(
                &fixture.0,
                &mut 30,
                &|| true,
                30,
                Duration::from_secs(2),
                focused_size::Product::Steam.excluded_roots(),
            ),
            Some(6),
        );
    }

    #[test]
    fn shared_tdx_requires_matching_product_and_prefers_the_newer_version() {
        assert!(is_tdx_family(
            "通达信金融终端",
            "(通达信)深圳市财富趋势科技股份有限公司"
        ));
        assert!(is_tdx_family(
            "通达信金融终端64",
            "深圳市财富趋势科技股份有限公司"
        ));
        assert!(!is_tdx_family("通达信金融终端", "Other publisher"));
        assert!(!is_tdx_family(
            "通达信更新工具",
            "深圳市财富趋势科技股份有限公司"
        ));
        assert!(version_priority("7.10") > version_priority("7.9"));
    }

    #[test]
    fn ownership_checks_use_component_boundaries() {
        assert!(below(r"c:\program files\app\bin", r"c:\program files\app"));
        assert!(!below(r"c:\program files\app2", r"c:\program files\app"));
        assert!(!below(r"c:\program files\app", r"c:\program files\app"));
    }
}
