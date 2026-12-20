use crate::core::AppEntry;
use std::sync::atomic::{AtomicBool, Ordering};

/// Outcome of the confirmed queue. A failed or uncertain launch is never retried
/// silently. `remaining` contains only entries that were not attempted.
#[derive(Debug, Default)]
pub struct BatchResult {
    pub succeeded: Vec<AppEntry>,
    pub failure: Option<(AppEntry, String)>,
    pub remaining: Vec<AppEntry>,
    pub cancelled: bool,
}

enum Attempt {
    Finished(Result<(), String>),
    CancelledBeforeLaunch,
}

/// Process a user-confirmed queue in order. Cancellation applies to work that has
/// not launched. It does not close a running uninstaller or dismiss Windows UAC.
pub fn run(
    queue: Vec<AppEntry>,
    cancelled: &AtomicBool,
    on_start: impl FnMut(&AppEntry),
) -> BatchResult {
    run_with(queue, cancelled, on_start, |app| {
        attempt_registered_uninstall(app, cancelled)
    })
}

fn run_with(
    queue: Vec<AppEntry>,
    cancelled: &AtomicBool,
    mut on_start: impl FnMut(&AppEntry),
    mut attempt: impl FnMut(&AppEntry) -> Attempt,
) -> BatchResult {
    let mut report = BatchResult::default();
    let mut pending = queue.into_iter();
    while let Some(app) = pending.next() {
        if cancelled.load(Ordering::Acquire) {
            report.cancelled = true;
            report.remaining.push(app);
            break;
        }
        if app.uninstall.is_none() {
            report.failure = Some((
                app,
                tr!(
                    "没有可用的系统卸载程序。",
                    "No supported uninstaller is available."
                )
                .into(),
            ));
            break;
        }
        if report.succeeded.iter().any(|done| done.id == app.id) {
            report.failure = Some((
                app,
                tr!(
                    "队列里有重复的应用，已停止。",
                    "Duplicate app in the queue. Stopped."
                )
                .into(),
            ));
            break;
        }
        on_start(&app);
        if cancelled.load(Ordering::Acquire) {
            report.cancelled = true;
            report.remaining.push(app);
            break;
        }
        match attempt(&app) {
            Attempt::Finished(Ok(())) => report.succeeded.push(app),
            Attempt::Finished(Err(reason)) => {
                report.failure = Some((app, reason));
                break;
            }
            Attempt::CancelledBeforeLaunch => {
                report.cancelled = true;
                report.remaining.push(app);
                break;
            }
        }
    }
    report.remaining.extend(pending);
    report
}

#[cfg(windows)]
fn attempt_registered_uninstall(selected: &AppEntry, cancelled: &AtomicBool) -> Attempt {
    validate_and_uninstall(
        selected,
        cancelled,
        crate::platform_inventory,
        |apps, entry| {
            crate::app_usage::annotate(apps)
                .get(&entry.id)
                .is_some_and(|usage| usage.running)
        },
        crate::platform_uninstall,
    )
}

#[cfg(any(windows, test))]
fn validate_and_uninstall(
    selected: &AppEntry,
    cancelled: &AtomicBool,
    mut inventory: impl FnMut() -> Result<(Vec<AppEntry>, Vec<String>), String>,
    running: impl FnOnce(&[AppEntry], &AppEntry) -> bool,
    uninstall: impl FnOnce(&AppEntry) -> Result<(), String>,
) -> Attempt {
    use crate::core::AppKind;

    let (current, _) = match inventory() {
        Ok(snapshot) => snapshot,
        Err(err) => {
            return Attempt::Finished(Err(trf!(
                "无法复核当前安装记录：{}",
                "Could not recheck the current installation: {}",
                err
            )));
        }
    };
    let Some(app) = current.iter().find(|entry| entry.id == selected.id) else {
        return Attempt::Finished(Err(tr!(
            "安装记录已变更或无法读取，请刷新列表。",
            "The installation record changed or could not be read. Refresh the list."
        )
        .into()));
    };
    if app.uninstall != selected.uninstall
        || app.kind != selected.kind
        || app.version != selected.version
        || app.name != selected.name
        || app.publisher != selected.publisher
        || app.install_location != selected.install_location
    {
        return Attempt::Finished(Err(tr!(
            "应用或卸载信息已变更，请刷新后重新确认。",
            "App or uninstall details changed. Refresh and review again."
        )
        .into()));
    }
    if cancelled.load(Ordering::Acquire) {
        return Attempt::CancelledBeforeLaunch;
    }
    if running(&current, app) {
        return Attempt::Finished(Err(tr!(
            "应用正在运行；关闭后刷新列表，再重新确认。",
            "The app is running. Close it, refresh the list, and review again."
        )
        .into()));
    }
    if cancelled.load(Ordering::Acquire) {
        return Attempt::CancelledBeforeLaunch;
    }
    if let Err(err) = uninstall(app) {
        return Attempt::Finished(Err(err));
    }

    // Some launchers return zero before their real uninstall process exits.
    // Do not count that result or start the next uninstaller until the installed
    // entry disappears. Do not poll indefinitely or launch any cleanup.
    let (after, warnings) = match inventory() {
        Ok(snapshot) => snapshot,
        Err(err) => {
            return Attempt::Finished(Err(trf!(
                "卸载程序已退出，但无法核实结果：{}",
                "The uninstaller finished but removal could not be verified: {}",
                err
            )));
        }
    };
    if after.iter().any(|entry| same_registration(entry, app)) {
        return Attempt::Finished(Err(
            tr!("卸载程序已退出，但安装记录仍存在。请确认卸载窗口是否已完成，再刷新列表。", "The uninstaller finished but the app is still listed. Check the uninstall window, then refresh.").into(),
        ));
    }
    let affected_warning = match app.kind {
        AppKind::Store => warnings
            .iter()
            .any(|warning| warning.starts_with("Current-user Store inventory:")),
        // The same desktop record can be returned through the other registry
        // view after a partial read. Any desktop read error makes absence unsafe
        // to interpret as verified removal.
        AppKind::Desktop => warnings
            .iter()
            .any(|warning| !warning.starts_with("Current-user Store inventory:")),
    };
    if affected_warning {
        return Attempt::Finished(Err(tr!(
            "卸载程序已退出，但安装记录读取不完整，无法核实结果。",
            "The uninstaller finished but incomplete inventory data prevented verification."
        )
        .into()));
    }
    Attempt::Finished(Ok(()))
}

#[cfg(any(windows, test))]
pub(crate) fn same_registration(current: &AppEntry, selected: &AppEntry) -> bool {
    if current.id == selected.id {
        return true;
    }
    // 32/64-bit registry views can share a physical key. Deduplication can
    // change which view appears in inventory. Treat an equivalent view alone
    // as still installed rather than claiming that the application disappeared.
    let registry_id = |entry: &AppEntry| {
        let mut fields = entry.id.splitn(3, ':');
        let hive = fields.next()?;
        let view = fields.next()?;
        let key = fields.next()?;
        if !matches!(hive, "HKLM" | "HKCU") || !matches!(view, "32" | "64") {
            return None;
        }
        Some((hive.to_owned(), key.to_ascii_lowercase()))
    };
    current.kind == selected.kind
        && registry_id(current).is_some_and(|id| Some(id) == registry_id(selected))
}

#[cfg(not(windows))]
fn attempt_registered_uninstall(app: &AppEntry, cancelled: &AtomicBool) -> Attempt {
    if cancelled.load(Ordering::Acquire) {
        return Attempt::CancelledBeforeLaunch;
    }
    Attempt::Finished(crate::platform_uninstall(app))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{AppKind, UninstallSpec};

    fn app(id: &str) -> AppEntry {
        AppEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            publisher: String::new(),
            version: String::new(),
            install_date: String::new(),
            size_kib: None,
            size_from_steam_manifest: false,
            kind: AppKind::Desktop,
            install_location: None,
            uninstall: Some(UninstallSpec::Desktop("fixture, never launched".into())),
        }
    }

    fn ids(entries: &[AppEntry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.id.as_str()).collect()
    }

    #[test]
    fn runs_in_order_and_stops_on_first_error() {
        let stop = AtomicBool::new(false);
        let mut launches = Vec::new();
        let mut progress = Vec::new();
        let result = run_with(
            vec![app("A"), app("B"), app("C")],
            &stop,
            |entry| progress.push(entry.id.clone()),
            |entry| {
                launches.push(entry.id.clone());
                Attempt::Finished(if entry.id == "B" {
                    Err("fixture error".into())
                } else {
                    Ok(())
                })
            },
        );
        assert_eq!(progress, ["A", "B"]);
        assert_eq!(launches, ["A", "B"]);
        assert_eq!(ids(&result.succeeded), ["A"]);
        assert_eq!(ids(&result.remaining), ["C"]);
        let (failed, reason) = result.failure.unwrap();
        assert_eq!(failed.id, "B");
        assert_eq!(reason, "fixture error");
        assert!(!result.cancelled);
    }

    #[test]
    fn stop_request_is_honored_before_starting_the_next_entry() {
        let stop = AtomicBool::new(false);
        let mut progress = Vec::new();
        let result = run_with(
            vec![app("A"), app("B"), app("C")],
            &stop,
            |entry| progress.push(entry.id.clone()),
            |_| {
                stop.store(true, Ordering::Release);
                Attempt::Finished(Ok(()))
            },
        );
        assert_eq!(ids(&result.succeeded), ["A"]);
        assert_eq!(ids(&result.remaining), ["B", "C"]);
        assert_eq!(progress, ["A"]);
        assert!(result.failure.is_none());
        assert!(result.cancelled);
    }

    #[test]
    fn stop_between_progress_and_launch_preserves_all_pending_apps() {
        let stop = AtomicBool::new(false);
        let result = run_with(
            vec![app("A"), app("B")],
            &stop,
            |_| stop.store(true, Ordering::Release),
            |_| panic!("No application should be launched"),
        );
        assert!(result.succeeded.is_empty());
        assert_eq!(ids(&result.remaining), ["A", "B"]);
        assert!(result.cancelled);
    }

    #[test]
    fn prelaunch_validation_can_cancel_and_preserve_current_entry() {
        let stop = AtomicBool::new(false);
        let result = run_with(
            vec![app("A"), app("B")],
            &stop,
            |_| {},
            |_| Attempt::CancelledBeforeLaunch,
        );
        assert!(result.succeeded.is_empty());
        assert_eq!(ids(&result.remaining), ["A", "B"]);
        assert!(result.cancelled);
    }

    #[test]
    fn validation_refuses_changed_identity_and_running_application() {
        let stop = AtomicBool::new(false);
        let selected = app("HKLM:64:product");
        let mut changed = selected.clone();
        changed.version = "new version".into();
        assert!(matches!(
            validate_and_uninstall(
                &selected,
                &stop,
                || Ok((vec![changed.clone()], vec![])),
                |_, _| panic!("changed identity must fail first"),
                |_| panic!("changed identity cannot launch")
            ),
            Attempt::Finished(Err(_))
        ));
        assert!(matches!(
            validate_and_uninstall(
                &selected,
                &stop,
                || Ok((vec![selected.clone()], vec![])),
                |_, _| true,
                |_| panic!("running app cannot launch")
            ),
            Attempt::Finished(Err(_))
        ));
    }

    #[test]
    fn verification_never_treats_a_detached_uninstaller_as_complete() {
        let stop = AtomicBool::new(false);
        let selected = app("HKLM:64:product");
        let mut other_view = selected.clone();
        other_view.id = "HKLM:32:Product".into();
        let mut polls = 0;
        let result = validate_and_uninstall(
            &selected,
            &stop,
            || {
                polls += 1;
                if polls == 1 {
                    Ok((vec![selected.clone()], vec![]))
                } else {
                    Ok((vec![other_view.clone()], vec![]))
                }
            },
            |_, _| false,
            |_| Ok(()),
        );
        assert!(matches!(result, Attempt::Finished(Err(_))));
        assert_eq!(polls, 2);
    }

    #[test]
    fn after_launch_requires_validated_removal_and_relevant_read_success() {
        let stop = AtomicBool::new(false);
        let selected = app("HKLM:64:product");
        for (warning, successful) in [
            (None, true),
            (Some("Current-user Store inventory: unavailable"), true),
            (Some("HKLM 64-bit inventory: unavailable"), false),
        ] {
            let mut polls = 0;
            let result = validate_and_uninstall(
                &selected,
                &stop,
                || {
                    polls += 1;
                    if polls == 1 {
                        Ok((vec![selected.clone()], vec![]))
                    } else {
                        Ok((vec![], warning.into_iter().map(str::to_owned).collect()))
                    }
                },
                |_, _| false,
                |_| Ok(()),
            );
            assert_eq!(matches!(result, Attempt::Finished(Ok(()))), successful);
        }
    }

    #[test]
    fn unsupported_and_repeated_entries_are_not_launched() {
        let stop = AtomicBool::new(false);
        let mut unsupported = app("X");
        unsupported.uninstall = None;
        let result = run_with(
            vec![unsupported, app("A")],
            &stop,
            |_| panic!("No progress should be reported"),
            |_| panic!("No application should be launched"),
        );
        assert_eq!(result.failure.unwrap().0.id, "X");
        assert_eq!(ids(&result.remaining), ["A"]);

        let mut launches = 0;
        let result = run_with(
            vec![app("A"), app("A")],
            &stop,
            |_| {},
            |_| {
                launches += 1;
                Attempt::Finished(Ok(()))
            },
        );
        assert_eq!(launches, 1);
        assert_eq!(result.failure.unwrap().0.id, "A");
    }
}
