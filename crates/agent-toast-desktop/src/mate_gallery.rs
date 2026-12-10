//! Sharing 2D mate characters through the gallery repo.
//!
//! - **Share**: a user character folder is packed into `<name>.zip` in the
//!   Downloads folder (`<name>/idle.png`, ...) and Explorer shows it. The
//!   repo's submission issue form opens from a button on the toast that
//!   follows, not along with Explorer: Windows only lets the process the user
//!   just clicked bring a window to the front, so opening both at once leaves
//!   one of them behind the other. The maintainer approves the issue and the
//!   repo's workflow turns it into a PR.
//! - **Gallery**: the repo publishes `index.json`; the app lists it and
//!   downloads a character's images into the characters folder, along with
//!   a `manifest.json` holding its gallery id. The id is the number of the
//!   issue it was submitted in, so nobody picks one and none collide. A
//!   character counts as installed by that id, not by folder name: a user's
//!   own character may share a name, and an installed one may be renamed.
//!   A downloaded character is not offered for sharing, since it is not the
//!   user's to submit.
//!
//! Only 2D characters are shared: a VRM model is tens of MB, past the issue
//! attachment limit, and carries licence terms and motion files that cannot
//! be checked automatically. Everything that comes from the network is held
//! to the same rules the characters folder is read with: mood file names
//! only, a size cap, and bytes that really are the image format they claim.

use crate::mate_characters::{
    characters_dir, entry_name, gallery_id, sprite_file, GALLERY_META, SPRITE_EXTS, SPRITE_STATES,
    USER_PREFIX,
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const RAW_BASE: &str = "https://raw.githubusercontent.com/hopoduck/agent-toast-mates/main";

/// Where the gallery files are read from. A debug build takes
/// `AGENT_TOAST_GALLERY_BASE` instead, so a local copy of the repo served over
/// HTTP can stand in for it during development.
fn raw_base() -> String {
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("AGENT_TOAST_GALLERY_BASE") {
        return base.trim_end_matches('/').to_string();
    }
    RAW_BASE.to_string()
}

const SUBMIT_URL: &str =
    "https://github.com/hopoduck/agent-toast-mates/issues/new?template=character.yml";

/// Cap on one mood image. Larger than any sane sprite, small enough that a
/// bad entry cannot fill the disk.
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 2 * 1024 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Deserialize)]
struct Index {
    characters: Vec<IndexEntry>,
}

#[derive(Deserialize)]
struct IndexEntry {
    id: String,
    name: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    license: String,
    files: Vec<String>,
}

/// One character the gallery offers, as shown on its card.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GalleryCharacter {
    /// Folder name in the gallery repo: the submission issue's number.
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    /// Licence id its submitter chose (`CC-BY-4.0`, `gallery-only`, ...).
    pub license: String,
    /// Folder name it is installed under when that name is still free.
    #[serde(skip)]
    pub folder: String,
    /// URL of its idle image, used as the card preview.
    pub preview: String,
    /// Mood images it ships, every one a valid mood file name.
    pub files: Vec<String>,
}

/// Gallery ids become URL path segments, so they are kept to a plain slug.
fn is_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// A character name made safe as a folder name: Windows-forbidden and control
/// characters dropped, and the trailing dots and spaces Windows would strip
/// removed up front. Mirrors `folderName` in `matePrompt.ts`.
pub(crate) fn folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(*c))
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']);
    if cleaned == "." || cleaned == ".." {
        String::new()
    } else {
        cleaned.to_string()
    }
}

/// True for `<mood>.<ext>` with a known mood and image format.
fn is_sprite_file_name(name: &str) -> bool {
    name.split_once('.')
        .is_some_and(|(stem, ext)| SPRITE_STATES.contains(&stem) && SPRITE_EXTS.contains(&ext))
}

/// The bytes are the image format the file name says.
fn has_image_signature(name: &str, bytes: &[u8]) -> bool {
    match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("png") => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        Some("gif") => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        Some("webp") => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

/// The idle file a character draws, picked by the scanner's format order.
fn idle_file(files: &[String]) -> Option<&String> {
    SPRITE_EXTS
        .iter()
        .find_map(|ext| files.iter().find(|f| **f == format!("idle.{ext}")))
}

/// Entries of `index.json` the app can use. One that names an unsafe id, has
/// no usable name, or lacks an idle image is dropped rather than failing the
/// whole list; file names outside the mood list are ignored.
fn parse_index(json: &str) -> Result<Vec<GalleryCharacter>, String> {
    let index: Index = serde_json::from_str(json).map_err(|e| format!("index.json: {e}"))?;
    Ok(index
        .characters
        .into_iter()
        .filter_map(|e| {
            let folder = folder_name(&e.name);
            if !is_slug(&e.id) || folder.is_empty() {
                return None;
            }
            let mut files: Vec<String> = e
                .files
                .into_iter()
                .filter(|f| is_sprite_file_name(f))
                .collect();
            files.sort();
            files.dedup();
            let preview = format!("{}/characters/{}/{}", raw_base(), e.id, idle_file(&files)?);
            Some(GalleryCharacter {
                id: e.id,
                name: e.name,
                author: e.author,
                description: e.description,
                license: e.license,
                folder,
                preview,
                files,
            })
        })
        .collect())
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent("agent-toast-gallery")
        .build()
        .map_err(|e| e.to_string())
}

/// GET `url`, refusing a body over `limit` bytes.
fn fetch(client: &reqwest::blocking::Client, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{url}: {e}"))?;
    let mut body = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut body)
        .map_err(|e| format!("{url}: {e}"))?;
    if body.len() as u64 > limit {
        return Err(format!("{url}: larger than {limit} bytes"));
    }
    Ok(body)
}

fn fetch_index(client: &reqwest::blocking::Client) -> Result<Vec<GalleryCharacter>, String> {
    let body = fetch(
        client,
        &format!("{}/index.json", raw_base()),
        MAX_INDEX_BYTES,
    )?;
    parse_index(&String::from_utf8_lossy(&body))
}

/// What a gallery character's `manifest.json` holds once installed.
#[derive(Serialize)]
struct InstalledMeta<'a> {
    id: &'a str,
    name: &'a str,
    author: &'a str,
    description: &'a str,
    license: &'a str,
}

/// Folder in `dir` already holding gallery character `id`, under any name.
fn installed_folder(dir: &Path, id: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_dir() && gallery_id(path).as_deref() == Some(id))
}

/// `name`, or `name (2)`, `name (3)`, ... when a folder of that name exists.
fn free_folder(dir: &Path, name: &str) -> Result<String, String> {
    std::iter::once(name.to_string())
        .chain((2..100).map(|n| format!("{name} ({n})")))
        .find(|candidate| !dir.join(candidate).exists())
        .ok_or_else(|| format!("no free folder name for {name}"))
}

/// Writes `character` into a new folder of `dir`, downloading each image
/// through `get`. Everything is downloaded and checked before anything is
/// written, so a failed download leaves no half character behind; `idle`
/// goes last because its arrival is what makes the folder show up as a
/// character. An existing folder is never written into: a name already taken
/// by another character gets a number instead.
fn install_into(
    dir: &Path,
    character: &GalleryCharacter,
    get: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    if let Some(existing) = installed_folder(dir, &character.id) {
        return Err(format!("already installed: {}", existing.display()));
    }
    let folder = free_folder(dir, &character.folder)?;
    let target = dir.join(&folder);
    let mut images = Vec::new();
    for file in &character.files {
        let url = format!("{}/characters/{}/{file}", raw_base(), character.id);
        let bytes = get(&url)?;
        if !has_image_signature(file, &bytes) {
            return Err(format!("{file} is not a valid image"));
        }
        images.push((file, bytes));
    }
    images.sort_by_key(|(file, _)| file.starts_with("idle."));
    let meta = serde_json::to_string_pretty(&InstalledMeta {
        id: &character.id,
        name: &character.name,
        author: &character.author,
        description: &character.description,
        license: &character.license,
    })
    .map_err(|e| e.to_string())?;

    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    // The manifest goes in before idle, so the folder never lists without it
    std::fs::write(target.join(GALLERY_META), meta).map_err(|e| e.to_string())?;
    for (file, bytes) in images {
        std::fs::write(target.join(file), bytes).map_err(|e| format!("{file}: {e}"))?;
    }
    Ok(format!("{USER_PREFIX}{folder}"))
}

/// Packs a 2D character folder into `<out_dir>/<name>.zip`, holding
/// `<name>/<mood image>` so the same zip can be extracted straight into the
/// characters folder. Only the image each mood actually draws goes in. A
/// character downloaded from the gallery is refused: it is someone else's.
fn export_into(chars_dir: &Path, name: &str, out_dir: &Path) -> Result<PathBuf, String> {
    let dir = chars_dir.join(name);
    if gallery_id(&dir).is_some() {
        return Err(format!("{name} was downloaded from the gallery"));
    }
    let files: Vec<String> = SPRITE_STATES
        .iter()
        .filter_map(|state| sprite_file(&dir, state))
        .collect();
    if !files.iter().any(|f| f.starts_with("idle.")) {
        return Err(format!("{name} is not a 2D character"));
    }

    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let path = out_dir.join(format!("{name}.zip"));
    let out = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut zip = zip::ZipWriter::new(out);
    // The images are already compressed; deflating them again saves nothing
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for file in files {
        let bytes = std::fs::read(dir.join(&file)).map_err(|e| format!("{file}: {e}"))?;
        zip.start_file(format!("{name}/{file}"), options)
            .and_then(|()| zip.write_all(&bytes).map_err(Into::into))
            .map_err(|e| format!("{file}: {e}"))?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(path)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// Characters the gallery offers.
#[tauri::command]
pub async fn list_mate_gallery() -> Result<Vec<GalleryCharacter>, String> {
    blocking(|| fetch_index(&client()?)).await
}

/// Download gallery character `id` into the characters folder. Returns the
/// new character's `user:` id.
#[tauri::command]
pub async fn install_mate_gallery(id: String) -> Result<String, String> {
    blocking(move || {
        let client = client()?;
        let character = fetch_index(&client)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| format!("not in the gallery: {id}"))?;
        install_into(&characters_dir(), &character, |url| {
            fetch(&client, url, MAX_FILE_BYTES)
        })
    })
    .await
}

/// Pack user character `id` for submission: write the zip to Downloads and
/// show it in Explorer. Returns the zip's path.
#[tauri::command]
pub async fn share_mate_character(id: String) -> Result<String, String> {
    blocking(move || {
        let name = entry_name(&id).ok_or("not a user character")?;
        let out_dir = dirs::download_dir().ok_or("no Downloads folder")?;
        let path = export_into(&characters_dir(), name, &out_dir)?;
        // Selecting the file puts it right under the cursor for dragging onto
        // the form. A convenience: the zip is written either way
        let reveal = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
        if let Err(e) = reveal {
            log::warn!("[MATE] failed to reveal {}: {e}", path.display());
        }
        Ok(path.to_string_lossy().into_owned())
    })
    .await
}

/// Open the gallery's submission issue form in the browser. Async so the
/// shell call never runs on the main thread.
#[tauri::command]
pub async fn open_mate_submit_form() -> Result<(), String> {
    blocking(|| open::that(SUBMIT_URL).map_err(|e| e.to_string())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "agent-toast-gallery-{tag}-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn character(files: &[&str]) -> GalleryCharacter {
        GalleryCharacter {
            id: "42".into(),
            name: "냥이".into(),
            author: String::new(),
            description: String::new(),
            license: "CC0-1.0".into(),
            folder: "냥이".into(),
            preview: String::new(),
            files: files.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn folder_names_drop_what_windows_cannot_store() {
        assert_eq!(folder_name("냥이. "), "냥이");
        assert_eq!(folder_name(r#"a/b\c:d*e?f"g<h>i|j"#), "abcdefghij");
        assert_eq!(folder_name(".."), "");
        assert_eq!(folder_name("  "), "");
    }

    #[test]
    fn the_index_keeps_only_safe_entries_and_mood_files() {
        let json = r#"{"characters":[
            {"id":"nyang","name":"냥이","author":"me","files":["working.png","idle.png","../x.png","idle.exe"]},
            {"id":"../evil","name":"x","files":["idle.png"]},
            {"id":"noidle","name":"x","files":["done.png"]},
            {"id":"noname","name":"..","files":["idle.png"]}
        ]}"#;
        let list = parse_index(json).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].files, ["idle.png", "working.png"]);
        assert_eq!(list[0].folder, "냥이");
        assert_eq!(
            list[0].preview,
            format!("{}/characters/nyang/idle.png", raw_base())
        );
    }

    #[test]
    fn the_preview_follows_the_scanners_format_order() {
        let json = r#"{"characters":[{"id":"a","name":"a","files":["idle.png","idle.webp"]}]}"#;
        assert!(parse_index(json).unwrap()[0]
            .preview
            .ends_with("/idle.webp"));
    }

    #[test]
    fn signatures_must_match_the_extension() {
        assert!(has_image_signature("idle.png", PNG));
        assert!(!has_image_signature("idle.gif", PNG));
        assert!(has_image_signature("idle.webp", b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(!has_image_signature("idle.png", b"<html>"));
    }

    #[test]
    fn install_writes_every_image_into_a_new_folder() {
        let tmp = TempDir::new("install");
        let id = install_into(&tmp.0, &character(&["done.png", "idle.png"]), |_| {
            Ok(PNG.to_vec())
        })
        .unwrap();
        assert_eq!(id, "user:냥이");
        assert!(tmp.0.join("냥이/idle.png").is_file());
        assert!(tmp.0.join("냥이/done.png").is_file());
        assert_eq!(gallery_id(&tmp.0.join("냥이")).as_deref(), Some("42"));
    }

    #[test]
    fn install_leaves_nothing_when_an_image_is_bad() {
        let tmp = TempDir::new("bad");
        let result = install_into(&tmp.0, &character(&["done.png", "idle.png"]), |url| {
            Ok(if url.ends_with("done.png") {
                b"<html>".to_vec()
            } else {
                PNG.to_vec()
            })
        });
        assert!(result.is_err());
        assert!(!tmp.0.join("냥이").exists());
    }

    #[test]
    fn a_name_taken_by_another_character_gets_a_number() {
        let tmp = TempDir::new("numbered");
        std::fs::create_dir_all(tmp.0.join("냥이")).unwrap();
        std::fs::write(tmp.0.join("냥이/idle.png"), b"mine").unwrap();
        let id = install_into(&tmp.0, &character(&["idle.png"]), |_| Ok(PNG.to_vec())).unwrap();
        assert_eq!(id, "user:냥이 (2)");
        assert_eq!(std::fs::read(tmp.0.join("냥이/idle.png")).unwrap(), b"mine");
    }

    #[test]
    fn an_installed_character_is_found_by_id_even_after_a_rename() {
        let tmp = TempDir::new("renamed");
        install_into(&tmp.0, &character(&["idle.png"]), |_| Ok(PNG.to_vec())).unwrap();
        std::fs::rename(tmp.0.join("냥이"), tmp.0.join("고양이")).unwrap();
        let result = install_into(&tmp.0, &character(&["idle.png"]), |_| Ok(PNG.to_vec()));
        assert!(result.is_err());
        assert!(!tmp.0.join("냥이").exists());
    }

    #[test]
    fn a_downloaded_character_is_not_offered_for_sharing() {
        let tmp = TempDir::new("reshare");
        install_into(&tmp.0, &character(&["idle.png"]), |_| Ok(PNG.to_vec())).unwrap();
        assert!(export_into(&tmp.0, "냥이", &tmp.0.join("out")).is_err());
    }

    #[test]
    fn export_packs_the_drawn_images_under_the_character_name() {
        let tmp = TempDir::new("export");
        let dir = tmp.0.join("chars/냥이");
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["idle.png", "idle.gif", "done.webp", "notes.txt"] {
            std::fs::write(dir.join(file), PNG).unwrap();
        }
        let path = export_into(&tmp.0.join("chars"), "냥이", &tmp.0.join("out")).unwrap();

        let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["냥이/done.webp", "냥이/idle.png"]);
        let mut bytes = Vec::new();
        zip.by_name("냥이/idle.png")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, PNG);
    }

    #[test]
    fn export_refuses_a_folder_without_idle() {
        let tmp = TempDir::new("noidle");
        std::fs::create_dir_all(tmp.0.join("chars/x")).unwrap();
        assert!(export_into(&tmp.0.join("chars"), "x", &tmp.0.join("out")).is_err());
    }
}
