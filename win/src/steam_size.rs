//! Read-only Steam package size evidence for entries already registered in Windows.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_INDEX: usize = 2 * 1024 * 1024;
const MAX_MANIFEST: usize = 512 * 1024;
const MAX_LIBRARIES: usize = 128;
const MAX_APP: u64 = 1 << 50; // Reject implausible metadata above one PiB.

fn decimal_u32(value: &str) -> Option<u32> {
    if value.is_empty() || value.len() > 10 || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub(super) fn registered_app_id(id: &str) -> Option<u32> {
    let mut parts = id.splitn(3, ':');
    if !matches!(parts.next()?, "HKCU" | "HKLM") || !matches!(parts.next()?, "32" | "64") {
        return None;
    }
    let key = parts.next()?;
    if !key.get(..10)?.eq_ignore_ascii_case("Steam App ") {
        return None;
    }
    let value = key.get(10..)?;
    let app = decimal_u32(value)?;
    (app != 0 && app.to_string() == value).then_some(app)
}

#[derive(Debug)]
enum Node {
    Text(String),
    Group(Vec<(String, Node)>),
}
impl Node {
    fn text(&self) -> Option<&str> {
        match self {
            Node::Text(s) => Some(s),
            _ => None,
        }
    }

    fn fields(&self) -> Option<&[(String, Node)]> {
        match self {
            Node::Group(v) => Some(v),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Node> {
        let mut found = self
            .fields()?
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key));
        let (_, item) = found.next()?;
        found.next().is_none().then_some(item)
    }
}

struct Reader<'a> {
    input: &'a [u8],
    pos: usize,
    fields: usize,
}
impl<'a> Reader<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input: input.trim_start_matches('\u{feff}').as_bytes(),
            pos: 0,
            fields: 0,
        }
    }

    fn skip(&mut self) {
        while let Some(c) = self.input.get(self.pos) {
            if c.is_ascii_whitespace() {
                self.pos += 1;
            } else if self.input[self.pos..].starts_with(b"//") {
                self.pos += self.input[self.pos..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .unwrap_or(self.input.len() - self.pos);
            } else {
                break;
            }
        }
    }

    fn value(&mut self) -> Option<String> {
        self.skip();
        if self.input.get(self.pos) != Some(&b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = Vec::new();
        while let Some(&byte) = self.input.get(self.pos) {
            self.pos += 1;
            match byte {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    // Valve writes doubled backslashes. Leave unknown escapes
                    // literal, permitting older library paths that use single backslashes.
                    if let Some(&next @ (b'\\' | b'"')) = self.input.get(self.pos) {
                        self.pos += 1;
                        out.push(next);
                    } else {
                        out.push(byte);
                    }
                }
                0..=31 => return None,
                _ => out.push(byte),
            }
        }
        None
    }

    fn group(&mut self, nested: bool, depth: usize) -> Option<Node> {
        if depth > 20 {
            return None;
        }
        let mut result = Vec::new();
        loop {
            self.skip();
            match self.input.get(self.pos) {
                None if !nested => return Some(Node::Group(result)),
                Some(b'}') if nested => {
                    self.pos += 1;
                    return Some(Node::Group(result));
                }
                Some(b'"') => {}
                _ => return None,
            }
            if self.fields >= 65_536 {
                return None;
            }
            self.fields += 1;
            let key = self.value()?;
            self.skip();
            let value = if self.input.get(self.pos) == Some(&b'{') {
                self.pos += 1;
                self.group(true, depth + 1)?
            } else {
                Node::Text(self.value()?)
            };
            result.push((key, value));
        }
    }
}

fn plain_directory_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with([' ', '.'])
        && !name.contains(['\\', '/', ':', '\0', '<', '>', '"', '|', '*', '?'])
        && !name.chars().any(char::is_control)
}

// A manifest must match its app-id filename. Nested keys don't count.
fn validated_manifest(text: &str, expected_id: u32) -> Option<(String, u64)> {
    let parsed = Reader::new(text).group(false, 0)?;
    let state = parsed.get("AppState")?;
    if decimal_u32(state.get("appid")?.text()?)? != expected_id {
        return None;
    }
    let flags = decimal_u32(state.get("StateFlags")?.text()?)?;
    if flags & 4 == 0 {
        return None;
    }
    let directory = state.get("installdir")?.text()?;
    if !plain_directory_name(directory) {
        return None;
    }
    let size = state.get("SizeOnDisk")?.text()?;
    if size.is_empty() || !size.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let bytes = size.parse::<u64>().ok()?;
    if !(1..=MAX_APP).contains(&bytes) {
        return None;
    }
    Some((directory.to_owned(), bytes.div_ceil(1024)))
}

fn library_paths(text: &str) -> Vec<PathBuf> {
    let Some(parsed) = Reader::new(text).group(false, 0) else {
        return Vec::new();
    };
    let Some(entries) = parsed.get("libraryfolders").and_then(Node::fields) else {
        return Vec::new();
    };
    let mut seen_slots = HashSet::new();
    let mut duplicates = HashSet::new();
    for (slot, _) in entries {
        if !seen_slots.insert(slot.as_str()) {
            duplicates.insert(slot.as_str());
        }
    }
    entries
        .iter()
        .filter_map(|(slot, value)| {
            if decimal_u32(slot).is_none() || duplicates.contains(slot.as_str()) {
                return None;
            }
            let path = value.text().or_else(|| value.get("path")?.text())?;
            if path.is_empty() {
                return None;
            }
            #[cfg(windows)]
            let path = path.replace('/', "\\");
            Some(PathBuf::from(path))
        })
        .take(MAX_LIBRARIES)
        .collect()
}

fn regular_file(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    metadata.is_file()
}

fn text_file(path: &Path, max: usize) -> Option<String> {
    if !regular_file(path) {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > max {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn unique_dirs(
    paths: impl IntoIterator<Item = PathBuf>,
    allowed_dir: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut checked = HashSet::new();
    paths
        .into_iter()
        .filter(|p| allowed_dir(p))
        .filter(|p| fs::canonicalize(p).is_ok_and(|canonical| checked.insert(canonical)))
        .take(MAX_LIBRARIES)
        .collect()
}

pub(super) fn registered_sizes(
    steam_roots: Vec<PathBuf>,
    requested: &BTreeSet<u32>,
    allowed_dir: impl Fn(&Path) -> bool,
) -> HashMap<u32, u64> {
    let mut found = HashMap::new();
    let mut ambiguous = HashSet::new();
    if requested.is_empty() {
        return found;
    }
    let mut libraries = Vec::new();
    for root in unique_dirs(steam_roots, &allowed_dir) {
        if !regular_file(&root.join("steam.exe")) {
            continue;
        }
        let index_dir = root.join("steamapps");
        if !allowed_dir(&index_dir) {
            continue;
        }
        libraries.push(root);
        if let Some(text) = text_file(&index_dir.join("libraryfolders.vdf"), MAX_INDEX) {
            libraries.extend(library_paths(&text));
        }
    }
    for library in unique_dirs(libraries, &allowed_dir) {
        let steamapps = library.join("steamapps");
        let common = steamapps.join("common");
        if !allowed_dir(&steamapps) || !allowed_dir(&common) {
            continue;
        }
        for &app in requested.iter().take(4096) {
            if ambiguous.contains(&app) {
                continue;
            }
            let file = steamapps.join(format!("appmanifest_{app}.acf"));
            let Some(text) = text_file(&file, MAX_MANIFEST) else {
                continue;
            };
            let Some((dirname, kib)) = validated_manifest(&text, app) else {
                continue;
            };
            if !allowed_dir(&common.join(dirname)) {
                continue;
            }
            // Multiple live libraries claiming the same app are ambiguous;
            // don't silently report whichever library happened to come first.
            if found.insert(app, kib).is_some() {
                found.remove(&app);
                ambiguous.insert(app);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("lasttrace-steam-{}-{unique}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn put_game(
        library: &Path,
        filename_app: u32,
        manifest_app: u32,
        folder: &str,
        flags: u32,
        size: u64,
    ) {
        let steamapps = library.join("steamapps");
        fs::create_dir_all(steamapps.join("common").join(folder)).unwrap();
        fs::write(
            steamapps.join(format!("appmanifest_{filename_app}.acf")),
            format!(
                r#""AppState"
            {{
                "name" "Test Game"
                "UserConfig" {{ "SizeOnDisk" "1" }}
                "SizeOnDisk" "{size}"
                "StateFlags" "{flags}"
                "installdir" "{folder}"
                "appid" "{manifest_app}"
            }}"#
            ),
        )
        .unwrap();
    }
    fn quoted_path(path: &Path) -> String {
        path.display()
            .to_string()
            .replace('\\', r"\\")
            .replace('"', r#"\""#)
    }

    #[test]
    fn only_canonical_steam_app_registrations_are_matched() {
        assert_eq!(registered_app_id("HKLM:32:Steam App 730"), Some(730));
        assert_eq!(registered_app_id("HKCU:64:steam app 570"), Some(570));
        for bad in [
            "HKLM:32:Steam App 0570",
            "HKLM:32:App 730",
            "HKLM:32:Steam App 730 extra",
            "HKLM:32:Steam App +730",
            "Store:Steam App 730",
            "HKLM:32:Steam App 0",
        ] {
            assert_eq!(registered_app_id(bad), None);
        }
    }

    #[test]
    fn reads_cs2_and_dota_by_id_across_default_and_secondary_libraries() {
        let fixture = Fixture::new();
        let main = fixture.0.join("Steam");
        let secondary = fixture.0.join("Game Library");
        put_game(&main, 570, 570, "dota 2 beta", 4, 42_900_000_000);
        put_game(
            &secondary,
            730,
            730,
            "Counter-Strike Global Offensive",
            4,
            75_300_000_000,
        );
        put_game(&secondary, 1000, 1000, "Unrequested Game", 4, 100);
        fs::write(main.join("steam.exe"), []).unwrap();
        fs::write(
            main.join("steamapps").join("libraryfolders.vdf"),
            format!(
                r#""libraryfolders" {{
               "0" {{ "path" "{}" "apps" {{ "570" "42" }} }}
               "1" {{ "path" "{}" "apps" {{ "730" "75" }} }}
            }}"#,
                quoted_path(&main),
                quoted_path(&secondary)
            ),
        )
        .unwrap();
        let sizes = registered_sizes(vec![main.clone()], &BTreeSet::from([570, 730]), |p| {
            p.starts_with(&fixture.0) && p.is_dir()
        });
        assert_eq!(
            sizes,
            HashMap::from([
                (570, 42_900_000_000_u64.div_ceil(1024)),
                (730, 75_300_000_000_u64.div_ceil(1024)),
            ])
        );
    }

    #[test]
    fn ignores_stale_incomplete_ambiguous_and_wrong_identity_manifests() {
        let fixture = Fixture::new();
        let main = fixture.0.join("Steam");
        let secondary = fixture.0.join("Library");
        put_game(&main, 570, 570, "Duplicate Dota", 4, 1000);
        put_game(&secondary, 570, 570, "Duplicate Dota", 4, 2000);
        put_game(&main, 730, 730, "Downloading CS2", 2, 1750);
        put_game(&secondary, 730, 123, "Wrong ID", 4, 1850);
        put_game(&main, 753, 753, "Stale Entry", 4, 2450);
        fs::remove_dir(main.join("steamapps/common/Stale Entry")).unwrap();
        fs::write(main.join("steam.exe"), []).unwrap();
        fs::write(
            main.join("steamapps/libraryfolders.vdf"),
            format!(
                r#""LibraryFolders" {{ "1" "{}" }}"#,
                quoted_path(&secondary)
            ),
        )
        .unwrap();
        let sizes = registered_sizes(vec![main], &BTreeSet::from([570, 730, 753]), |p| {
            p.starts_with(&fixture.0) && p.is_dir()
        });
        assert!(sizes.is_empty());
    }

    #[test]
    fn parser_does_not_trust_nested_size_duplicates_or_traversal() {
        let wrong = r#""AppState" {
            "appid" "730" "StateFlags" "4" "installdir" ".."
            "InstalledDepots" { "SizeOnDisk" "4000" }
        }"#;
        assert!(validated_manifest(wrong, 730).is_none());
        let duplicate = r#""AppState" {
            "appid" "730" "StateFlags" "4" "installdir" "Game"
            "SizeOnDisk" "4000" "sizeondisk" "8000"
        }"#;
        assert!(validated_manifest(duplicate, 730).is_none());
        assert!(
            library_paths(r#""libraryfolders" { "1" { "apps" { "path" "C:\\\\Wrong" } } }"#)
                .is_empty()
        );
    }
}
