use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug)]
pub struct App {
    pub path: PathBuf,
    pub bundle_id: String,
    pub name: String,
    pub version: String,
    pub kind: Kind,
    pub running: bool,
    pub size: Option<u64>,
    pub created: Option<SystemTime>,
    pub icon: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Desktop,
    Store,
    Protected,
}

#[derive(Clone, Debug)]
pub struct Root {
    pub path: PathBuf,
    pub removable: bool,
}

pub fn exact_path(path: &Path) -> bool {
    path.is_absolute()
        && fs::canonicalize(path).is_ok_and(|canonical| canonical.as_os_str() == path.as_os_str())
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

fn plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file())
}

pub fn valid_id(id: &str) -> bool {
    id.len() <= 255
        && id.contains('.')
        && id.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
}

pub fn app_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        && plain_directory(path)
        && exact_path(path)
        && plain_file(&path.join("Contents/Info.plist"))
        && exact_path(&path.join("Contents/Info.plist"))
}

pub fn removable_path(path: &Path, roots: &[Root]) -> bool {
    app_path(path)
        && roots.iter().any(|root| {
            root.removable
                && path.strip_prefix(&root.path).is_ok_and(|relative| {
                    let components: Vec<_> = relative.components().collect();
                    (1..=2).contains(&components.len())
                        && components.iter().enumerate().all(|(index, component)| {
                            matches!(component, std::path::Component::Normal(name) if
                                !name.to_string_lossy().starts_with('.') &&
                                (index + 1 == components.len() ||
                                 !name.to_string_lossy().to_ascii_lowercase().ends_with(".app")))
                        })
                })
        })
}

pub fn candidates(roots: &[Root]) -> Vec<(PathBuf, bool)> {
    let mut result = Vec::new();
    for root in roots {
        if !exact_path(&root.path) || !plain_directory(&root.path) {
            continue;
        }
        if let Ok(entries) = fs::read_dir(&root.path) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let p = entry.path();
                if app_path(&p) {
                    result.push((p, root.removable));
                } else if plain_directory(&p)
                    && exact_path(&p)
                    && !p.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("app")
                            || e.eq_ignore_ascii_case("bundle")
                            || e.eq_ignore_ascii_case("framework")
                    })
                    && let Ok(children) = fs::read_dir(p)
                {
                    for child in children.flatten() {
                        let p = child.path();
                        if !child.file_name().to_string_lossy().starts_with('.') && app_path(&p) {
                            result.push((p, root.removable));
                        }
                    }
                }
            }
        }
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    result.dedup_by(|a, b| a.0 == b.0);
    result
}

// Validate that all eligible inventory roots and their first-level vendor
// directories are readable before attributing user data to a removed copy.
pub fn checked_candidates(roots: &[Root]) -> Option<Vec<(PathBuf, bool)>> {
    let mut result = Vec::new();
    for root in roots.iter().filter(|root| root.removable) {
        match fs::symlink_metadata(&root.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            _ if !exact_path(&root.path) || !plain_directory(&root.path) => return None,
            _ => {}
        }
        for entry in fs::read_dir(&root.path).ok()? {
            let entry = entry.ok()?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let p = entry.path();
            if app_path(&p) {
                result.push((p, true));
            } else if entry.file_type().ok()?.is_dir()
                && !p.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("app")
                        || e.eq_ignore_ascii_case("bundle")
                        || e.eq_ignore_ascii_case("framework")
                })
            {
                for child in fs::read_dir(p).ok()? {
                    let child = child.ok()?;
                    let p = child.path();
                    if !child.file_name().to_string_lossy().starts_with('.') && app_path(&p) {
                        result.push((p, true));
                    }
                }
            }
        }
    }
    Some(result)
}

// Logical byte count, not APFS allocation or a promise of reclaimed space.
// Refuse to report partial values. Never follow symbolic links.
pub fn logical_size(path: &Path, limit: usize) -> Option<u64> {
    if !exact_path(path) {
        return None;
    }
    let mut stack = vec![path.to_path_buf()];
    let mut bytes = 0u64;
    let mut visited = 0usize;
    while let Some(current) = stack.pop() {
        visited += 1;
        if visited > limit {
            return None;
        }
        let metadata = fs::symlink_metadata(&current).ok()?;
        let kind = metadata.file_type();
        if kind.is_dir() {
            for entry in fs::read_dir(current).ok()? {
                if stack.len().saturating_add(visited) >= limit {
                    return None;
                }
                stack.push(entry.ok()?.path());
            }
        } else if kind.is_file() {
            bytes = bytes.checked_add(metadata.len())?;
        }
    }
    Some(bytes)
}

pub fn residual_candidates(home: &Path, id: &str) -> Vec<PathBuf> {
    if !valid_id(id) || !exact_path(home) || id.to_ascii_lowercase().starts_with("com.apple.") {
        return Vec::new();
    }
    let lib = home.join("Library");
    [
        lib.join("Application Support").join(id),
        lib.join("Caches").join(id),
        lib.join("Preferences").join(format!("{id}.plist")),
        lib.join("Saved Application State")
            .join(format!("{id}.savedState")),
        lib.join("Logs").join(id),
        lib.join("Containers").join(id),
    ]
    .into_iter()
    .filter(|p| exact_path(p) && (plain_directory(p) || plain_file(p)))
    .collect()
}

pub fn safe_icon(bundle: &Path, icon_name: &str) -> Option<PathBuf> {
    if icon_name.is_empty()
        || icon_name.starts_with('.')
        || icon_name.contains(['/', '\\'])
        || !app_path(bundle)
    {
        return None;
    }
    let icon = bundle.join("Contents/Resources").join(icon_name);
    [icon.clone(), icon.with_extension("icns")]
        .into_iter()
        .find(|p| plain_file(p) && exact_path(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("lasttrace-fixture-{}-{label}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }
        fn app(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.join("Contents")).unwrap();
            fs::write(path.join("Contents/Info.plist"), b"plist").unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn standalone_and_nested_bundles_but_not_embedded_helpers() {
        let fixture = Fixture::new("inventory");
        let app = fixture.app("Outer.app");
        let nested = fixture.app("Vendor/Separate.app");
        let helper = fixture.app("Outer.app/Contents/Helper.app");
        let root = [Root {
            path: fixture.0.clone(),
            removable: true,
        }];
        assert_eq!(candidates(&root), vec![(app.clone(), true), (nested, true)]);
        assert!(removable_path(&app, &root));
        assert!(!removable_path(&helper, &root));
        assert!(!removable_path(
            &app,
            &[Root {
                path: fixture.0.clone(),
                removable: false
            }]
        ));
    }

    #[test]
    fn only_exact_unshared_residual_paths() {
        let fixture = Fixture::new("residuals");
        let preferences = fixture.0.join("Library/Preferences");
        fs::create_dir_all(&preferences).unwrap();
        fs::write(preferences.join("org.example.app.plist"), b"x").unwrap();
        fs::write(preferences.join("org.example.app.shared.plist"), b"x").unwrap();
        for id in ["org/example/app", "..", "org.example.*", "com.apple.finder"] {
            assert!(residual_candidates(&fixture.0, id).is_empty());
        }
        assert_eq!(
            residual_candidates(&fixture.0, "org.example.app"),
            vec![preferences.join("org.example.app.plist")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_identity_and_skips_symlink_sizes() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new("symlink");
        let app = fixture.app("Outer.app");
        let original = fixture.0.join("original");
        fs::write(&original, [0u8; 800]).unwrap();
        symlink(&original, app.join("link")).unwrap();
        symlink(&app, fixture.0.join("Alias.app")).unwrap();
        assert!(!app_path(&fixture.0.join("Alias.app")));
        assert_eq!(logical_size(&app, 30), Some(5));
        assert_eq!(logical_size(&app, 1), None);
        let redirected = fixture.0.join("Library");
        symlink(&app, redirected).unwrap();
        assert!(residual_candidates(&fixture.0, "org.example.app").is_empty());
    }
}
