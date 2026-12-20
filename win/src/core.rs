use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    Desktop,
    Store,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UninstallSpec {
    Desktop(String),
    Store(String),
}

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub install_date: String,
    pub size_kib: Option<u64>,
    pub size_from_steam_manifest: bool,
    pub kind: AppKind,
    pub install_location: Option<PathBuf>,
    pub uninstall: Option<UninstallSpec>,
}

pub fn leftover_preview(app: &AppEntry) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        safe_install_dir(app).into_iter().collect()
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Vec::new()
    }
}

/// Move only a candidate shown by leftover_preview. The caller must obtain
/// explicit consent for this exact path, after the registered uninstaller ran.
pub fn quarantine(app: &AppEntry, selected: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};
        let source = safe_install_dir(app).ok_or("No eligible leftover directory")?;
        if source != selected {
            return Err("The selected directory is no longer eligible".into());
        }
        let base = crate::windows::local_app_data()?.join("LastTrace");
        ensure_real_dir(&base)?;
        let base = base.join("Quarantine");
        ensure_real_dir(&base)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?;
        // create_dir, not create_dir_all, reserves a fresh non-overwriting destination.
        let slot = base.join(format!("{}-{}", now.as_nanos(), std::process::id()));
        fs::create_dir(&slot).map_err(|e| format!("Could not reserve a quarantine folder: {e}"))?;
        let manifest = slot.join("original-path.txt");
        let original = app.install_location.as_ref().unwrap_or(&source);
        let data = slot.join("data");
        let destination = data.join(source.file_name().ok_or("Invalid leftover name")?);
        let result = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut note = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&manifest)?;
            writeln!(
                note,
                "Move the quarantined folder from data to this original path (do not overwrite an existing installation):"
            )?;
            writeln!(note, "{}", original.display())?;
            note.sync_all()?;
            fs::create_dir(&data)?;
            fs::rename(&source, &destination)
        })();
        if let Err(err) = result {
            // Remove only the empty folder and text file this transaction created.
            let _ = fs::remove_dir(&data);
            let _ = fs::remove_file(&manifest);
            let _ = fs::remove_dir(&slot);
            return Err(format!(
                "Could not move the directory. No application files were deleted: {err}"
            ));
        }
        Ok(destination)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, selected);
        Err("Quarantine is only supported on Windows".into())
    }
}

#[cfg(windows)]
fn ensure_real_dir(path: &Path) -> Result<(), String> {
    match std::fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("Could not create quarantine directory: {e}")),
    }
    if crate::windows::real_directory(path) {
        Ok(())
    } else {
        Err("Quarantine directory is not a regular local directory".into())
    }
}

#[cfg(windows)]
fn safe_install_dir(app: &AppEntry) -> Option<PathBuf> {
    use std::path::Component;
    if app.kind != AppKind::Desktop {
        return None;
    }
    let raw = app.install_location.as_ref()?;
    if !crate::windows::local_dos_path(raw) || !crate::windows::real_directory(raw) {
        return None;
    }
    // Never guess based on a partial match or scan unrelated directories. A
    // direct child of the user's Programs folder is the only supported scope.
    let root = crate::windows::local_app_data().ok()?.join("Programs");
    if !crate::windows::real_directory(&root) {
        return None;
    }
    let path = std::fs::canonicalize(raw).ok()?;
    if path.parent()? != std::fs::canonicalize(root).ok()? {
        return None;
    }
    let name = match path.components().next_back()? {
        Component::Normal(name) => name.to_str()?,
        _ => return None,
    };
    // Prevent broad publisher/group folders and paths that merely happen to
    // be referenced by an uninstall entry. Names must match exactly.
    if app.name.trim().is_empty() || !name.eq_ignore_ascii_case(app.name.trim()) {
        return None;
    }
    Some(path)
}
