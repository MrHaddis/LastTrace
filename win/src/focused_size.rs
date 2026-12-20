//! Read-only size evidence for desktop packages with launcher-style layouts.
#[cfg(windows)]
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Product {
    Steam,
    Douyin,
    Doubao,
    Jianying,
    DingTalk,
}

impl Product {
    pub(super) fn classify(name: &str, publisher: &str) -> Option<Self> {
        let original_publisher = publisher;
        let publisher: String = publisher
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match name.trim().to_lowercase().as_str() {
            "steam"
                if matches!(
                    publisher.as_str(),
                    "valve" | "valvecorporation" | "valvecorp"
                ) =>
            {
                Some(Self::Steam)
            }
            "抖音" | "douyin"
                if publisher.contains("microlivevision")
                    || original_publisher.contains("微播视界") =>
            {
                Some(Self::Douyin)
            }
            "豆包" | "doubao"
                if publisher.contains("chuntianzhiyun")
                    || original_publisher.contains("春田知韵") =>
            {
                Some(Self::Doubao)
            }
            "剪映专业版" | "剪映" | "jianyingpro"
                if publisher.contains("shenzhenlianmeng")
                    || original_publisher.contains("脸萌") =>
            {
                Some(Self::Jianying)
            }
            "钉钉" | "dingtalk"
                if publisher.contains("alibaba")
                    || publisher.contains("dingtalk")
                    || original_publisher.contains("钉钉")
                    || original_publisher.contains("阿里巴巴") =>
            {
                Some(Self::DingTalk)
            }
            _ => None,
        }
    }

    pub(super) fn executables(self) -> &'static [&'static str] {
        match self {
            Self::Steam => &["Steam.exe"],
            Self::Douyin => &[
                "Douyin.exe",
                "DouyinLauncher.exe",
                "DouyinDesktop.exe",
                "DouyinClient.exe",
            ],
            Self::Doubao => &["Doubao.exe", "DoubaoLauncher.exe"],
            Self::Jianying => &["JianyingPro.exe", "JianyingProLauncher.exe"],
            Self::DingTalk => &["DingTalk.exe", "DingtalkLauncher.exe", "DingTalkLite.exe"],
        }
    }

    fn leaves(self) -> &'static [&'static str] {
        match self {
            Self::Steam => &["Steam"],
            Self::Douyin => &["Douyin", "DouyinDesktop", "抖音"],
            Self::Doubao => &["Doubao", "豆包"],
            Self::Jianying => &["JianyingPro", "剪映", "剪映专业版"],
            Self::DingTalk => &["DingTalk", "DingDing", "钉钉"],
        }
    }

    pub(super) fn excluded_roots(self) -> &'static [&'static str] {
        match self {
            Self::Steam => &["steamapps", "userdata", "depotcache"],
            _ => &[],
        }
    }

    pub(super) fn skips_nested(self, root: &str, child: &str) -> bool {
        child
            .strip_prefix(root)
            .and_then(|suffix| suffix.strip_prefix('\\'))
            .and_then(|rest| rest.split('\\').next())
            .is_some_and(|name| {
                self.excluded_roots()
                    .iter()
                    .any(|x| name.eq_ignore_ascii_case(x))
            })
    }
}

fn path_component_is_version(value: &str) -> bool {
    let value = value
        .strip_prefix("app-")
        .or_else(|| value.strip_prefix("v"))
        .unwrap_or(value);
    !value.is_empty()
        && value.len() <= 36
        && value.contains('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_'))
}

#[cfg(windows)]
fn binary_matches(product: Product, path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    product
        .executables()
        .iter()
        .any(|exe| name.eq_ignore_ascii_case(exe))
        && path
            .to_str()
            .and_then(|s| crate::app_icon::checked_file(s, &["exe"]))
            .is_some()
}

#[cfg(windows)]
fn app_binary_beneath(product: Product, root: &Path) -> bool {
    fn layout(product: Product, dir: &Path, depth: usize, remaining: &mut usize) -> bool {
        if !crate::windows::real_directory(dir) || *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        if product
            .executables()
            .iter()
            .any(|exe| binary_matches(product, &dir.join(exe)))
        {
            return true;
        }
        if depth == 0 || product == Product::Steam {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        entries.take(96).flatten().any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy().to_lowercase();
            (matches!(
                name.as_str(),
                "application" | "apps" | "versions" | "app" | "bin" | "x64" | "win64"
            ) || path_component_is_version(&name))
                && layout(product, &entry.path(), depth - 1, remaining)
        })
    }

    layout(product, root, 3, &mut 72)
}

#[cfg(windows)]
pub(super) fn valid_root(product: Product, path: &Path) -> Option<String> {
    let key = super::path_key(path)?;
    if !super::specific_desktop_dir(&key)
        || !crate::windows::fixed_local_drive(path)
        || !app_binary_beneath(product, path)
    {
        return None;
    }
    Some(key)
}

#[cfg(windows)]
fn canonical_product_root(product: Product, path: &Path) -> Option<PathBuf> {
    // Prefer the actual product folder over a version subfolder, but never
    // promote through arbitrary parents or outside a verified product layout.
    for parent in path
        .ancestors()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                product
                    .leaves()
                    .iter()
                    .any(|leaf| name.eq_ignore_ascii_case(leaf))
            })
            && valid_root(product, parent).is_some()
        {
            return Some(parent.to_path_buf());
        }
    }
    valid_root(product, path).map(|_| path.to_path_buf())
}

#[cfg(windows)]
fn unique_root(product: Product, candidates: Vec<PathBuf>) -> Result<Option<PathBuf>, ()> {
    let mut valid = BTreeMap::new();
    for path in candidates {
        if let Some(root) = canonical_product_root(product, &path)
            && let Some(key) = super::path_key(&root)
        {
            valid.insert(key, root);
        }
    }
    let outermost: Vec<_> = valid
        .iter()
        .filter(|(path, _)| !valid.keys().any(|other| super::below(path, other)))
        .collect();
    match outermost.as_slice() {
        [] => Ok(None),
        [(_, path)] => Ok(Some((*path).clone())),
        _ => Err(()),
    }
}

#[cfg(windows)]
pub(super) fn resolve(product: Product, app: &crate::core::AppEntry) -> Option<PathBuf> {
    use crate::{app_icon, windows};

    if let Some(path) = app.install_location.as_deref()
        && let Some(p) = canonical_product_root(product, path)
    {
        return Some(p);
    }
    let from_files = [
        app_icon::load_registered(app).map(|(path, _)| path),
        super::verified_uninstaller_file(app),
    ]
    .into_iter()
    .flatten()
    .filter_map(|file| file.parent().map(Path::to_path_buf))
    .collect();
    if let Some(path) = unique_root(product, from_files).ok()? {
        return Some(path);
    }
    if product == Product::Steam {
        use winreg::{
            RegKey,
            enums::{
                HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
            },
        };
        let mut paths = Vec::new();
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                let Ok(key) = RegKey::predef(root)
                    .open_subkey_with_flags(r"Software\Valve\Steam", KEY_READ | view)
                else {
                    continue;
                };
                for field in ["SteamPath", "InstallPath"] {
                    if let Ok(path) = key.get_value::<String, _>(field) {
                        paths.push(PathBuf::from(path.trim().replace('/', "\\")));
                    }
                }
            }
        }
        if let Some(path) = unique_root(product, paths).ok()? {
            return Some(path);
        }
    }

    let shortcuts = crate::app_usage::size_shortcut_targets(product.leaves())
        .into_iter()
        .filter(|file| binary_matches(product, file))
        .filter_map(|file| file.parent().map(Path::to_path_buf))
        .collect();
    if let Some(path) = unique_root(product, shortcuts).ok()? {
        return Some(path);
    }

    let roots = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(
            windows::local_app_data()
                .ok()
                .into_iter()
                .flat_map(|local| [local.join("Programs"), local]),
        );
    let candidates = roots
        .flat_map(|base| product.leaves().iter().map(move |leaf| base.join(leaf)))
        .collect();
    unique_root(product, candidates).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_names_and_publishers_do_not_match_other_apps() {
        assert_eq!(
            Product::classify("Steam", "Valve Corporation"),
            Some(Product::Steam)
        );
        assert_eq!(
            Product::classify("抖音", "Beijing Microlive Vision Technology Co., Ltd."),
            Some(Product::Douyin)
        );
        assert_eq!(
            Product::classify("豆包", "Beijing Chuntian Zhiyun Technology Co., Ltd."),
            Some(Product::Doubao)
        );
        assert_eq!(
            Product::classify("剪映专业版", "Shenzhen Lianmeng Technology"),
            Some(Product::Jianying)
        );
        assert_eq!(Product::classify("steam", "unknown publisher"), None);
        assert_eq!(Product::classify("steam game", "Valve Corporation"), None);
        assert!(Product::Douyin.executables().contains(&"Douyin.exe"));
        assert!(Product::Jianying.leaves().contains(&"JianyingPro"));
    }

    #[cfg(windows)]
    #[test]
    fn unrelated_custom_install_paths_work_for_each_product() {
        let base = std::env::current_dir().unwrap().join(format!(
            "lasttrace-focused-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id(),
        ));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fs::create_dir(&base).unwrap();
        let _cleanup = Cleanup(base.clone());
        for (product, path, exe) in [
            (Product::Steam, "steam-client-copy", "Steam.exe"),
            (
                Product::Douyin,
                r"douyin-custom\Application\8.8.1",
                "Douyin.exe",
            ),
            (Product::Doubao, r"doubao-custom\app-2.40.20", "Doubao.exe"),
            (
                Product::Jianying,
                r"editor-custom\Apps\11.2.0.14339",
                "JianyingPro.exe",
            ),
        ] {
            let location = base.join(path);
            fs::create_dir_all(&location).unwrap();
            fs::write(location.join(exe), b"fixture").unwrap();
            let root = base.join(path.split('\\').next().unwrap());
            assert!(valid_root(product, &root).is_some(), "{product:?}");
            assert!(!app_binary_beneath(product, &base));
        }
    }

    #[test]
    fn steam_exclusions_are_exact_and_version_names_are_bounded() {
        assert!(Product::Steam.skips_nested(r"d:\steam", r"d:\steam\steamapps\common\game"));
        assert!(!Product::Steam.skips_nested(r"d:\steam", r"d:\steam\steamapps-other"));
        assert!(!Product::Steam.skips_nested(r"d:\steam", r"d:\steam-other\steamapps"));
        assert!(path_component_is_version("app-2.40.20"));
        assert!(path_component_is_version("11.2.0.14339"));
        assert!(!path_component_is_version("..\\"));
    }
}
