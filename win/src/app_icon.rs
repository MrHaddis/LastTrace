//! Read-only icons from local registered Win32 resources or the exact Store package.
use crate::core::{AppEntry, AppKind};
use std::{
    ffi::c_void,
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    ptr::{NonNull, null_mut},
};
use winreg::{RegKey, enums::*};

const SIZE: usize = 32;
const BYTES: usize = SIZE * SIZE * 4;
const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
type Handle = *mut c_void;

#[link(name = "shell32")]
unsafe extern "system" {
    fn ExtractIconExW(
        file: *const u16,
        index: i32,
        large: *mut Handle,
        small: *mut Handle,
        count: u32,
    ) -> u32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn DestroyIcon(icon: Handle) -> i32;
    fn DrawIconEx(
        dc: Handle,
        x: i32,
        y: i32,
        icon: Handle,
        w: i32,
        h: i32,
        step: u32,
        brush: Handle,
        flags: u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn ExpandEnvironmentStringsW(source: *const u16, dest: *mut u16, size: u32) -> u32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn DeleteDC(dc: Handle) -> i32;
    fn CreateDIBSection(
        dc: Handle,
        info: *const DibInfo,
        usage: u32,
        pixels: *mut Handle,
        section: Handle,
        offset: u32,
    ) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn GdiFlush() -> i32;
}

#[repr(C)]
struct DibInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bpp: u16,
    compression: u32,
    image_size: u32,
    xppm: i32,
    yppm: i32,
    colors_used: u32,
    colors_important: u32,
}

struct Icon(Handle);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

struct Surface {
    dc: Handle,
    bitmap: Handle,
    previous: Handle,
    pixels: NonNull<[u8; BYTES]>,
}
impl Drop for Surface {
    fn drop(&mut self) {
        // Release the DC before attempting to free the bitmap even if restore fails.
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}
impl Surface {
    fn new() -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return None;
        }
        let info = DibInfo {
            size: std::mem::size_of::<DibInfo>() as u32,
            width: SIZE as i32,
            height: -(SIZE as i32),
            planes: 1,
            bpp: 32,
            compression: 0,
            image_size: BYTES as u32,
            xppm: 0,
            yppm: 0,
            colors_used: 0,
            colors_important: 0,
        };
        let mut pixels = null_mut();
        let bitmap = unsafe { CreateDIBSection(dc, &info, 0, &mut pixels, null_mut(), 0) };
        if bitmap.is_null() || pixels.is_null() {
            unsafe {
                DeleteDC(dc);
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
            }
            return None;
        }
        let previous = unsafe { SelectObject(dc, bitmap) };
        if previous.is_null() || previous as isize == -1 {
            unsafe {
                DeleteDC(dc);
                DeleteObject(bitmap);
            }
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            previous,
            pixels: NonNull::new(pixels.cast())?,
        })
    }

    fn draw(&mut self, icon: &Icon, background: u8) -> Option<[u8; BYTES]> {
        unsafe {
            self.pixels.as_mut().fill(background);
            // DI_NORMAL uses the icon mask and image, including legacy masked icons.
            let ok = DrawIconEx(
                self.dc,
                0,
                0,
                icon.0,
                SIZE as i32,
                SIZE as i32,
                0,
                null_mut(),
                3,
            );
            let flushed = GdiFlush();
            if ok == 0 || flushed == 0 {
                return None;
            }
            Some(*self.pixels.as_ref())
        }
    }
}

fn parse_display_icon(value: &str) -> Option<(&str, i32)> {
    let value = value.trim();
    if value.is_empty() || value.len() > 8_192 || value.contains('\0') {
        return None;
    }
    if let Some(quoted) = value.strip_prefix('"') {
        let (path, tail) = quoted.split_once('"')?;
        let tail = tail.trim();
        let index = if tail.is_empty() {
            0
        } else {
            tail.strip_prefix(',')?.trim().parse().ok()?
        };
        Some((path, index))
    } else if let Some((path, index)) = value.rsplit_once(',') {
        match index.trim().parse() {
            Ok(index) => Some((path.trim_end(), index)),
            // A comma is permitted in the registered filename.
            Err(_) => Some((value, 0)),
        }
    } else {
        Some((value, 0))
    }
}

fn safe_component(name: &str) -> bool {
    if name.ends_with(['.', ' '])
        || name.starts_with(' ')
        || name.contains([':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].into_iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn fixed_path(value: &str) -> Option<PathBuf> {
    checked_file(value, &["exe", "dll", "ico"])
}

pub(crate) fn checked_file(value: &str, extensions: &[&str]) -> Option<PathBuf> {
    let value = value.replace('/', "\\");
    let bytes = value.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
        return None;
    }
    if !value[3..]
        .split('\\')
        .all(|part| !part.is_empty() && part != "." && part != ".." && safe_component(part))
    {
        return None;
    }
    let path = Path::new(&value);
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !extensions.contains(&extension.as_str()) {
        return None;
    }
    let root = [u16::from(bytes[0]), 58, 92, 0];
    // DRIVE_FIXED only: a drive letter may otherwise refer to a network share.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
        return None;
    }
    let mut cursor = PathBuf::from(&value[..3]);
    let mut components = path.components().skip(2).peekable();
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return None;
        };
        cursor.push(part);
        let meta = fs::symlink_metadata(&cursor).ok()?;
        // Reject symlinks, reparse points, junctions, and mounted directories.
        if meta.file_attributes() & 0x400 != 0
            || (components.peek().is_some() && !meta.is_dir())
            || (components.peek().is_none() && !meta.is_file())
        {
            return None;
        }
    }
    Some(cursor)
}

pub(crate) fn load_registered(app: &AppEntry) -> Option<(PathBuf, i32)> {
    if app.kind != AppKind::Desktop {
        return None;
    }
    let mut id = app.id.splitn(3, ':');
    let root = match id.next()? {
        "HKLM" => HKEY_LOCAL_MACHINE,
        "HKCU" => HKEY_CURRENT_USER,
        _ => return None,
    };
    let view = match id.next()? {
        "64" => KEY_WOW64_64KEY,
        "32" => KEY_WOW64_32KEY,
        _ => return None,
    };
    let key = id
        .next()
        .filter(|k| !k.is_empty() && !k.contains(['\\', '/', '\0']))?;
    let row = RegKey::predef(root)
        .open_subkey_with_flags(format!(r"{UNINSTALL}\{key}"), KEY_READ | view)
        .ok()?;
    let value: String = row.get_value("DisplayIcon").ok()?;
    let (file, index) = parse_display_icon(value.trim_start_matches('@'))?;
    let expanded = expand_icon_path(file)?;
    Some((fixed_path(&expanded)?, index))
}

// Expansion itself is read-only. Its result still goes through the fixed-drive,
// no-reparse, no-device and extension checks before any icon call is made.
fn expand_icon_path(value: &str) -> Option<String> {
    if !value.contains('%') {
        return Some(value.to_owned());
    }
    let input: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let required = unsafe { ExpandEnvironmentStringsW(input.as_ptr(), null_mut(), 0) };
    if !(2..=32768).contains(&required) {
        return None;
    }
    let mut output = vec![0_u16; required as usize];
    let written =
        unsafe { ExpandEnvironmentStringsW(input.as_ptr(), output.as_mut_ptr(), required) };
    if written == 0 || written > required {
        return None;
    }
    String::from_utf16(&output[..written as usize - 1]).ok()
}

fn to_rgba(black: &[u8; BYTES], white: &[u8; BYTES]) -> Vec<u8> {
    black
        .chunks_exact(4)
        .zip(white.chunks_exact(4))
        .flat_map(|(b, w)| {
            // Over black: C*a. Over white: C*a + 255*(1-a).
            // Treat legacy XOR pixels, which cannot be represented by RGBA, as opaque.
            let alpha = if (0..3).any(|i| w[i] < b[i]) {
                255
            } else {
                let delta = (0..3).map(|i| u16::from(w[i] - b[i])).sum::<u16>();
                255 - (delta + 1) / 3
            };
            let unpremultiply = |c: u8| {
                if alpha == 0 {
                    0
                } else {
                    ((u16::from(c) * 255 + alpha / 2) / alpha).min(255) as u8
                }
            };
            [
                unpremultiply(b[2]),
                unpremultiply(b[1]),
                unpremultiply(b[0]),
                alpha as u8,
            ]
        })
        .collect()
}

fn normalized_name(name: &str) -> Option<String> {
    let key = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    (key.chars().count() >= 3).then_some(key)
}

fn desktop_names(name: &str, publisher: &str, version: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut add = |name: &str| {
        if let Some(key) = normalized_name(name) {
            if !keys.contains(&key) {
                keys.push(key)
            }
        }
    };
    add(name);
    let mut parts: Vec<&str> = name.split_ascii_whitespace().collect();
    while parts.len() > 1 {
        let word = parts.last().unwrap().trim_matches(['(', ')', '[', ']']);
        let version_label = word.trim_start_matches(['v', 'V']);
        let is_version = version_label.contains('.')
            && version_label
                .bytes()
                .all(|x| x.is_ascii_digit() || x == b'.')
            && version_label.bytes().any(|x| x.is_ascii_digit());
        if !is_version
            && (version.is_empty() || !word.eq_ignore_ascii_case(version))
            && !["x64", "x86", "arm64", "64-bit", "32-bit"]
                .iter()
                .any(|x| word.eq_ignore_ascii_case(x))
        {
            break;
        }
        parts.pop();
    }
    let stripped = parts.join(" ");
    add(&stripped);
    let first = publisher
        .split_ascii_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches([',', '.']);
    if first.chars().count() >= 3 && parts.len() > 1 && parts[0].eq_ignore_ascii_case(first) {
        add(&parts[1..].join(" "));
    }
    keys
}

fn checked_directory(directory: &Path) -> Option<PathBuf> {
    if !crate::windows::local_dos_path(directory) {
        return None;
    }
    let s = directory.to_str()?;
    let root: Vec<u16> = s.get(..3)?.encode_utf16().chain([0]).collect();
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 || !crate::windows::real_directory(directory) {
        return None;
    }
    Some(directory.to_path_buf())
}

fn desktop_fallback(app: &AppEntry) -> Option<(PathBuf, i32)> {
    let directory = checked_directory(app.install_location.as_deref()?)?;
    let keys = desktop_names(&app.name, &app.publisher, &app.version);
    // No arbitrary exe selection; a unique stem must match an exact candidate.
    // Chromium-family apps often register the parent of the Application folder.
    let mut found = Vec::new();
    let application = directory.join("Application");
    for root in [Some(directory), checked_directory(&application)]
        .into_iter()
        .flatten()
    {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.take(256).flatten() {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            {
                continue;
            }
            let Some(stem) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(normalized_name)
            else {
                continue;
            };
            if !keys.contains(&stem) {
                continue;
            }
            if let Some(path) = path.to_str().and_then(fixed_path) {
                found.push(path)
            }
        }
    }
    if found.len() == 1 {
        found.pop().map(|path| (path, 0))
    } else {
        None
    }
}

fn manifest_logos(xml: &str) -> Vec<String> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_str(xml);
    let mut app_logos = Vec::new();
    let mut package_logo = None;
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(tag) | Event::Empty(tag)
                if tag.local_name().as_ref() == b"VisualElements" =>
            {
                for a in tag.attributes().flatten() {
                    if matches!(
                        a.key.local_name().as_ref(),
                        b"Square44x44Logo" | b"SmallLogo" | b"Square150x150Logo" | b"Logo"
                    ) && let Ok(value) = a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    {
                        if !app_logos.contains(&value.to_string()) {
                            app_logos.push(value.into_owned());
                        }
                    }
                }
            }
            Event::Start(tag) if tag.local_name().as_ref() == b"Logo" => {
                if let Ok(raw) = reader.read_text(tag.name())
                    && let Ok(value) = raw.decode()
                    && let Ok(value) = quick_xml::escape::unescape(&value)
                {
                    package_logo = Some(value.trim().to_owned());
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    app_logos.extend(package_logo);
    app_logos
}

fn manifest_text(bytes: &[u8]) -> Option<String> {
    match bytes {
        [bom @ (0xff | 0xfe), other, data @ ..]
            if (*bom, *other) == (0xff, 0xfe) || (*bom, *other) == (0xfe, 0xff) =>
        {
            if data.len() % 2 != 0 {
                return None;
            }
            let units = data
                .chunks_exact(2)
                .map(|x| {
                    if *bom == 0xff {
                        u16::from_le_bytes([x[0], x[1]])
                    } else {
                        u16::from_be_bytes([x[0], x[1]])
                    }
                })
                .collect::<Vec<_>>();
            String::from_utf16(&units).ok()
        }
        _ => std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .ok()
            .map(str::to_owned),
    }
}

fn store_icon(app: &AppEntry) -> Option<Vec<u8>> {
    use std::io::Read;
    let manifest = app.install_location.as_ref()?.join("AppxManifest.xml");
    let manifest = checked_file(manifest.to_str()?, &["xml"])?;
    let mut bytes = Vec::new();
    fs::File::open(&manifest)
        .ok()?
        .take(512 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 512 * 1024 {
        return None;
    }
    let xml = manifest_text(&bytes)?;
    manifest_logos(&xml).into_iter().take(12).find_map(|raw| {
        let relative = raw.replace('/', "\\");
        if !relative
            .split('\\')
            .all(|part| !part.is_empty() && !matches!(part, "." | "..") && safe_component(part))
        {
            return None;
        }
        let logo = manifest.parent()?.join(relative);
        if !logo.extension()?.eq_ignore_ascii_case("png") {
            return None;
        }
        let stem = logo.file_stem()?.to_str()?;
        let mut candidates = Vec::new();
        // Microsoft package graphic qualifiers. Try normal artwork first at
        // approximately row size; allow the many common scale-only packages.
        for size in [32, 40, 48, 44, 36, 24, 20, 16, 64, 256] {
            for qualifier in ["_altform-unplated", "_altform-lightunplated", ""] {
                candidates
                    .push(logo.with_file_name(format!("{stem}.targetsize-{size}{qualifier}.png")));
            }
        }
        candidates.push(logo.clone());
        for scale in [100, 125, 150, 200, 400, 80] {
            candidates.push(logo.with_file_name(format!("{stem}.scale-{scale}.png")));
        }
        decode_logo(&candidates)
    })
}

fn decode_logo(candidates: &[PathBuf]) -> Option<Vec<u8>> {
    candidates.iter().find_map(|x| {
        let file = checked_file(x.to_str()?, &["png"])?;
        let file = fs::File::open(file).ok()?;
        if file.metadata().ok()?.len() > 2 * 1024 * 1024 {
            return None;
        }
        let mut reader =
            image::ImageReader::with_format(std::io::BufReader::new(file), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(1024);
        limits.max_image_height = Some(1024);
        limits.max_alloc = Some(16 * 1024 * 1024);
        reader.limits(limits);
        let decoded = reader.decode().ok()?;
        let resized = decoded
            .resize(
                SIZE as u32,
                SIZE as u32,
                image::imageops::FilterType::Lanczos3,
            )
            .into_rgba8();
        let mut centered = image::RgbaImage::new(SIZE as u32, SIZE as u32);
        image::imageops::replace(
            &mut centered,
            &resized,
            ((SIZE as u32 - resized.width()) / 2).into(),
            ((SIZE as u32 - resized.height()) / 2).into(),
        );
        centered
            .as_raw()
            .chunks_exact(4)
            .any(|p| p[3] != 0)
            .then(|| centered.into_raw())
    })
}

pub fn load(app: &AppEntry) -> Option<Vec<u8>> {
    if app.kind == AppKind::Store {
        return store_icon(app);
    }
    load_registered(app)
        .and_then(|(path, index)| extract(&path, index))
        .or_else(|| desktop_fallback(app).and_then(|(path, index)| extract(&path, index)))
}

fn extract(file: &Path, index: i32) -> Option<Vec<u8>> {
    let file: Vec<u16> = file.to_str()?.encode_utf16().chain([0]).collect();
    let mut raw = null_mut();
    // Resource extraction only. Never execute the path, use ShellExecute, or invoke its file association.
    let count = unsafe { ExtractIconExW(file.as_ptr(), index, &mut raw, null_mut(), 1) };
    if raw.is_null() {
        return None;
    }
    let icon = Icon(raw);
    if count != 1 {
        return None;
    }
    let mut surface = Surface::new()?;
    let black = surface.draw(&icon, 0)?;
    let white = surface.draw(&icon, 255)?;
    let rgba = to_rgba(&black, &white);
    rgba.chunks_exact(4).any(|p| p[3] != 0).then_some(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_manifest_prefers_small_app_logo() {
        let xml = r#"<Package><Properties><Logo>Assets\Package.png</Logo></Properties>
            <Applications><Application>
            <uap:VisualElements Square44x44Logo="Assets\App&amp;More.png"/>
            </Application></Applications></Package>"#;
        assert_eq!(
            manifest_logos(xml),
            vec![r"Assets\App&More.png", r"Assets\Package.png"]
        );
        assert_eq!(
            manifest_logos(
                "<Package><Properties><Logo>Assets/Pkg.png</Logo></Properties></Package>"
            ),
            vec!["Assets/Pkg.png"]
        );
    }

    #[test]
    fn installed_name_fallback_removes_version_and_architecture_only() {
        assert_eq!(
            desktop_names("Google Chrome 148.0.0 (x64)", "Google LLC", "148.0.0"),
            vec!["googlechrome14800x64", "googlechrome", "chrome"]
        );
        assert_eq!(
            desktop_names("Contoso Tool beta", "Unrelated", ""),
            vec!["contosotoolbeta"]
        );
    }

    #[test]
    fn manifest_supports_utf16_with_bom_and_rejects_truncation() {
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend("字标".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(manifest_text(&utf16).as_deref(), Some("字标"));
        utf16.pop();
        assert_eq!(manifest_text(&utf16), None);
    }

    #[test]
    fn parses_quotes_and_numeric_index_without_executing() {
        assert_eq!(
            parse_display_icon(r#""C:\My App\a,b.exe", -42"#),
            Some((r"C:\My App\a,b.exe", -42))
        );
        assert_eq!(
            parse_display_icon(r"C:\App\a,b.ico"),
            Some((r"C:\App\a,b.ico", 0))
        );
        assert_eq!(parse_display_icon(r#""C:\App\a.exe" /argument"#), None);
    }

    #[test]
    fn rejects_unsafe_paths_before_using_windows_apis() {
        for path in [
            r"\\host\share\app.exe",
            r"\\?\C:\app.exe",
            r"C:app.exe",
            r"C:\foo\..\app.exe",
            r"C:\CON.exe",
            r"C:\a.exe:payload",
            r"C:\foo.\app.exe",
        ] {
            assert!(fixed_path(path).is_none(), "{path}");
        }
    }

    #[test]
    fn recovers_unpremultiplied_rgba() {
        let mut black = [0; BYTES];
        let mut white = [255; BYTES];
        black[..4].copy_from_slice(&[0, 32, 128, 0]);
        white[..4].copy_from_slice(&[127, 159, 255, 0]);
        let output = to_rgba(&black, &white);
        assert_eq!(output.len(), BYTES);
        assert_eq!(&output[..8], &[255, 64, 0, 128, 0, 0, 0, 0]);
    }
}
