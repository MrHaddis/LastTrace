//! Resolve HoYoPlay game roots for size measurement only.
#[cfg(windows)]
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

struct Game {
    biz: &'static str,
    executables: &'static [&'static str],
}

const GAMES: &[Game] = &[
    Game {
        biz: "hk4e_cn",
        executables: &["YuanShen.exe"],
    },
    Game {
        biz: "hk4e_global",
        executables: &["GenshinImpact.exe"],
    },
    Game {
        biz: "hyg_cn",
        executables: &["PetitPlanet.exe"],
    },
    Game {
        biz: "hyg_global",
        executables: &["PetitPlanet.exe"],
    },
    Game {
        biz: "nap_cn",
        executables: &["ZenlessZoneZero.exe"],
    },
    Game {
        biz: "nap_global",
        executables: &["ZenlessZoneZero.exe"],
    },
];

fn registered_game(id: &str, publisher: &str) -> Option<&'static Game> {
    let mut parts = id.splitn(3, ':');
    if !matches!(parts.next()?, "HKLM" | "HKCU") || !matches!(parts.next()?, "32" | "64") {
        return None;
    }
    let key = parts.next()?;
    let publisher: String = publisher
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if !matches!(
        publisher.as_str(),
        "mihoyo" | "mihoyocoltd" | "cognospherepteltd"
    ) {
        return None;
    }
    GAMES.iter().find(|game| {
        key.eq_ignore_ascii_case(game.biz)
            || key
                .get(..game.biz.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(game.biz))
                && key.get(game.biz.len()..).is_some_and(|suffix| {
                    let Some(suffix) = suffix.strip_prefix('_') else {
                        return false;
                    };
                    let mut tokens = suffix.split('_');
                    tokens.next().is_some_and(is_number)
                        && tokens.next().is_some_and(is_number)
                        && tokens.all(|part| {
                            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric())
                        })
                })
    })
}

fn is_number(value: &str) -> bool {
    !value.is_empty() && value.len() <= 6 && value.bytes().all(|b| b.is_ascii_digit())
}

fn version_key(value: &str) -> bool {
    value
        .split_once('_')
        .is_some_and(|(major, minor)| is_number(major) && is_number(minor))
}

#[cfg(windows)]
pub(crate) fn game_dirs(
    entries: &[crate::core::AppEntry],
    keep_going: &impl Fn() -> bool,
) -> BTreeMap<String, PathBuf> {
    use crate::core::AppKind;
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
    };

    let mut found = BTreeMap::new();
    let wanted: Vec<_> = entries
        .iter()
        .filter(|entry| entry.kind == AppKind::Desktop && entry.size_kib.is_none())
        .filter_map(|entry| registered_game(&entry.id, &entry.publisher).map(|game| (entry, game)))
        .collect();
    if wanted.is_empty() {
        return found;
    }

    let mut candidates = BTreeMap::<&str, BTreeMap<String, PathBuf>>::new();
    let user = RegKey::predef(HKEY_CURRENT_USER);
    for base in [r"Software\miHoYo\HYP", r"Software\Cognosphere\HYP"] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(root) = user.open_subkey_with_flags(base, KEY_READ | view) else {
                continue;
            };
            for version in root
                .enum_keys()
                .take(64)
                .filter_map(Result::ok)
                .filter(|key| version_key(key))
            {
                if !keep_going() {
                    return BTreeMap::new();
                }
                for game in GAMES
                    .iter()
                    .filter(|g| wanted.iter().any(|(_, w)| w.biz == g.biz))
                {
                    let Ok(key) = root.open_subkey_with_flags(
                        format!("{version}\\{}", game.biz),
                        KEY_READ | view,
                    ) else {
                        continue;
                    };
                    if key
                        .get_value::<String, _>("GameBiz")
                        .ok()
                        .is_some_and(|biz| {
                            !biz.trim().is_empty() && !biz.eq_ignore_ascii_case(game.biz)
                        })
                    {
                        continue;
                    }
                    let Ok(path) = key.get_value::<String, _>("GameInstallPath") else {
                        continue;
                    };
                    let dir = PathBuf::from(path.trim().trim_end_matches('\\'));
                    if let Some(normalized) = validate_game_dir(&dir, game) {
                        candidates
                            .entry(game.biz)
                            .or_default()
                            .insert(normalized, dir);
                    }
                }
            }
        }
    }

    let mut approved = BTreeMap::<String, (String, PathBuf)>::new();
    for (entry, game) in wanted {
        if let Some(dirs) = candidates.get(game.biz)
            && dirs.len() == 1
            && let Some((key, dir)) = dirs.first_key_value()
        {
            // Ordinary registry paths are still used for uninstall and clean-up.
            // Do not count a shared or ambiguous game root twice.
            if !entries.iter().any(|other| {
                other.id != entry.id
                    && other.install_location.as_ref().is_some_and(|loc| {
                        loc.to_string_lossy().trim_end_matches('\\').to_lowercase() == *key
                    })
            }) {
                approved.insert(entry.id.clone(), (key.clone(), dir.clone()));
            }
        }
    }
    for (id, (path, dir)) in &approved {
        if !approved
            .iter()
            .any(|(other_id, (other, _))| id != other_id && overlaps(path, other))
        {
            found.insert(id.clone(), dir.clone());
        }
    }
    found
}

fn overlaps(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('\\'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('\\'))
}

#[cfg(windows)]
fn validate_game_dir(dir: &Path, game: &Game) -> Option<String> {
    use crate::windows::{fixed_local_drive, real_directory};
    use std::os::windows::fs::MetadataExt;

    let raw = dir.to_str()?;
    if raw.len() <= 3 || !fixed_local_drive(dir) || !real_directory(dir) {
        return None;
    }
    let path = raw.to_lowercase();
    let first = path.get(3..)?.split('\\').next()?;
    if matches!(
        first,
        "windows" | "system volume information" | "$recycle.bin" | "programdata"
    ) || path.contains(r"\windowsapps\")
    {
        return None;
    }
    if !game.executables.iter().any(|exe| {
        fs::symlink_metadata(dir.join(exe))
            .is_ok_and(|meta| meta.is_file() && (meta.file_attributes() & (0x400 | 0x1000)) == 0)
    }) {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_require_registered_hoyo_products() {
        for (key, biz, exe) in [
            ("hk4e_cn", "hk4e_cn", "YuanShen.exe"),
            (
                "hyg_cn_1_1_someChannel_production",
                "hyg_cn",
                "PetitPlanet.exe",
            ),
            (
                "nap_cn_1_1_test_production",
                "nap_cn",
                "ZenlessZoneZero.exe",
            ),
        ] {
            let game = registered_game(&format!("HKLM:64:{key}"), "miHoYo Co.,Ltd").unwrap();
            assert_eq!(game.biz, biz);
            assert_eq!(game.executables, &[exe]);
        }
        for key in [
            "hyg_cn_fake",
            "hyg_cn_1_1_..",
            "miHoYo Launcher",
            "hyg_cn_1_",
        ] {
            assert!(registered_game(&format!("HKLM:64:{key}"), "miHoYo Co.,Ltd").is_none());
        }
        assert!(registered_game("HKLM:64:nap_cn", "Other Publisher").is_none());
        assert!(registered_game("Store:64:nap_cn", "miHoYo Co.,Ltd").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_game_requires_its_own_executable_in_a_real_directory() {
        let root = std::env::temp_dir().join(format!(
            "lasttrace-hoyoplay-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&root).unwrap();
        let game = registered_game("HKLM:64:hyg_cn", "miHoYo Co.,Ltd").unwrap();
        fs::write(root.join("launcher.exe"), b"launcher fixture").unwrap();
        assert!(validate_game_dir(&root, game).is_none());
        fs::write(root.join("PetitPlanet.exe"), b"game fixture").unwrap();
        assert!(validate_game_dir(&root, game).is_some());
        let other = registered_game("HKLM:64:nap_cn", "miHoYo Co.,Ltd").unwrap();
        assert!(validate_game_dir(&root, other).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn version_and_overlap_checks_do_not_use_prefix_guesses() {
        assert!(version_key("1_1"));
        assert!(!version_key("1_1_extra"));
        assert!(!version_key("InstallPath"));
        assert!(overlaps(r"d:\games\a", r"d:\games\a\data"));
        assert!(overlaps(r"d:\games\a", r"d:\games\a"));
        assert!(!overlaps(r"d:\games\a", r"d:\games\abc"));
    }
}
