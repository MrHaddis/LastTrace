use crate::core::{self, AppEntry, AppKind};
use std::path::PathBuf;

pub(crate) struct Candidate {
    pub(crate) app: AppEntry,
    pub(crate) path: PathBuf,
    pub(crate) selected: bool,
}

pub(crate) struct Review {
    pub(crate) app_count: usize,
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) note: Option<String>,
}

impl Review {
    pub(crate) fn into_selected(self) -> Vec<Candidate> {
        self.candidates
            .into_iter()
            .filter(|item| item.selected)
            .collect()
    }
}

pub(crate) struct Outcome {
    pub(crate) app_name: String,
    pub(crate) path: PathBuf,
    pub(crate) result: Result<PathBuf, String>,
}

pub(crate) fn scan(apps: Vec<AppEntry>) -> Review {
    let mut review = Review {
        app_count: apps.len(),
        candidates: Vec::new(),
        note: None,
    };
    if apps.iter().all(|app| app.kind != AppKind::Desktop) {
        review.note = Some(
            tr!(
                "商店应用仅使用 Windows 自带卸载，不另外扫描或清理。",
                "Store apps use Windows uninstall only, with no additional folder cleanup."
            )
            .into(),
        );
        return review;
    }
    let current = match desktop_inventory() {
        Ok(current) => current,
        Err(error) => {
            review.note = Some(error);
            return review;
        }
    };
    let proposed: Vec<_> = apps
        .into_iter()
        .filter(|app| app.kind == AppKind::Desktop)
        .flat_map(|app| {
            core::leftover_preview(&app)
                .into_iter()
                .map(move |path| Candidate {
                    app: app.clone(),
                    path,
                    selected: false,
                })
        })
        .collect();
    review.candidates = unique_unclaimed(proposed, &current);
    review.note = Some(tr!(
        "仅检查能明确归属的用户级安装目录，不扫共享目录、注册表或个人文件夹。",
        "Only checks attributable per-user installation folders, not shared folders, the registry, or personal folders."
    ).into());
    review
}

pub(crate) fn apply(selected: Vec<Candidate>) -> Vec<Outcome> {
    selected.into_iter().filter(|item| item.selected).map(|item| {
        // Re-read the catalog just before moving each item. A reinstall, another
        // registered owner, or an uncertain inventory aborts this specific move.
        let result = desktop_inventory().and_then(|current| {
            if has_owner(&current, &item) {
                return Err(tr!("应用已重新安装或有其他应用使用此目录，没有移动。", "The app was reinstalled or another app claims this folder. Nothing was moved.").into());
            }
            core::quarantine(&item.app, &item.path)
        });
        Outcome { app_name: item.app.name, path: item.path, result }
    }).collect()
}

fn desktop_inventory() -> Result<Vec<AppEntry>, String> {
    match crate::platform_inventory() {
        Ok((apps, warnings))
            if warnings
                .iter()
                .all(|warning| warning.starts_with("Current-user Store inventory:")) =>
        {
            Ok(apps)
        }
        Ok(_) => Err(tr!(
            "无法完整读取安装记录，未检查或移动目录。",
            "The installed app list is incomplete. No folders were inspected or moved."
        )
        .into()),
        Err(error) => Err(trf!(
            "无法复核安装记录：{}",
            "Could not recheck installed apps: {}",
            error
        )),
    }
}

fn folded(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn overlaps(one: &std::path::Path, two: &std::path::Path) -> bool {
    let a = folded(one);
    let b = folded(two);
    !a.is_empty()
        && !b.is_empty()
        && (a == b
            || a.strip_prefix(&b)
                .is_some_and(|rest| rest.starts_with('\\'))
            || b.strip_prefix(&a)
                .is_some_and(|rest| rest.starts_with('\\')))
}

fn canonical_overlap(raw: &std::path::Path, candidate: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        if !crate::windows::local_dos_path(raw) || !crate::windows::real_directory(raw) {
            return false;
        }
        std::fs::canonicalize(raw)
            .ok()
            .is_some_and(|actual| overlaps(&actual, candidate))
    }
    #[cfg(not(windows))]
    {
        let _ = (raw, candidate);
        false
    }
}

fn has_owner(current: &[AppEntry], proposed: &Candidate) -> bool {
    current.iter().any(|app| {
        #[cfg(any(windows, test))]
        if crate::batch::same_registration(app, &proposed.app) {
            return true;
        }
        app.install_location.as_ref().is_some_and(|path| {
            canonical_overlap(path, &proposed.path)
                || proposed
                    .app
                    .install_location
                    .as_ref()
                    .is_some_and(|original| overlaps(path, original))
        })
    })
}

fn unique_unclaimed(proposed: Vec<Candidate>, current: &[AppEntry]) -> Vec<Candidate> {
    let keep: Vec<_> = proposed
        .iter()
        .enumerate()
        .map(|(index, item)| {
            !has_owner(current, item)
                && !proposed.iter().enumerate().any(|(other, candidate)| {
                    other != index && overlaps(&item.path, &candidate.path)
                })
        })
        .collect();
    proposed
        .into_iter()
        .zip(keep)
        .filter_map(|(item, keep)| keep.then_some(item))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(id: &str, location: &str) -> Candidate {
        Candidate {
            app: AppEntry {
                id: id.into(),
                name: id.into(),
                publisher: String::new(),
                version: String::new(),
                install_date: String::new(),
                size_kib: None,
                size_from_steam_manifest: false,
                kind: AppKind::Desktop,
                install_location: Some(location.into()),
                uninstall: None,
            },
            path: location.into(),
            selected: false,
        }
    }

    #[test]
    fn review_never_defaults_to_selected() {
        let mut review = Review {
            app_count: 2,
            candidates: vec![example("a", "C:/a"), example("b", "C:/b")],
            note: None,
        };
        review.candidates[1].selected = true;
        let selected = review.into_selected();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].app.id, "b");
    }

    #[test]
    fn ignores_reinstalled_shared_or_ambiguous_directories() {
        let stale = example("stale", "C:/apps/old");
        let a = example("a", "C:/apps/shared");
        let b = example("b", "c:/apps/SHARED/plugin");
        let taken = example("c", "C:/apps/taken");
        let safe = example("d", "C:/apps/unique");
        let current = vec![
            example("stale", "C:/apps/old").app,
            example("other", "c:/apps/taken/sub").app,
        ];
        let found = unique_unclaimed(vec![stale, a, b, taken, safe], &current);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app.id, "d");
    }
}
