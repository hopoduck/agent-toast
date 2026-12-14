//! User characters for the desktop mate, dropped into
//! `%LOCALAPPDATA%\agent-toast\characters`.
//!
//! - A folder holding an `idle` image is a 2D character. Each mood is one
//!   image named after it (`done.webp`, `ask.gif`, ...); an animated webp or
//!   gif plays as is. A folder without `idle` is not a character at all.
//! - A folder holding a `.vrm` file is a 3D character. Motion files next to
//!   the model, named after the mood (`idle.vrma`, `done.vrma`, ...), play in
//!   that mood; moods without one keep the `idle` motion, or the built-in
//!   resting pose when there is no `idle.vrma` either, and only the expression
//!   changes. A model wins over an `idle` image when a folder has both.
//! - Every character is a folder. A bare `.vrm` file was a character of its
//!   own up to v1.8.0, so one found in the folder is moved into a folder of
//!   its name (`migrate_bare_models`) rather than dropped, and a selection of
//!   it follows the move.
//!
//! The folder name is the character's name. Characters are addressed
//! as `user:<entry name>`, and that name may only ever be a single entry of
//! the characters folder, so the webview cannot reach any other file.
//!
//! The same rules are written into the folder as `README.txt` whenever it is
//! opened from the settings (`mate_characters_readme.txt`). Keep the two in step.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Prefix that sets user characters apart from the built-in ones in settings.
pub(crate) const USER_PREFIX: &str = "user:";

/// Images a 2D character may provide. `idle` is required, the rest fall back
/// to it (`poke` falls back to the squash effect alone, `walk`, shown while
/// the character is dragged sideways, to the tilt alone).
pub(crate) const SPRITE_STATES: [&str; 8] = [
    "idle", "working", "done", "ask", "error", "pet", "poke", "walk",
];

/// Accepted image formats, in the order one is picked when a state has several.
pub(crate) const SPRITE_EXTS: [&str; 3] = ["webp", "png", "gif"];

/// Motion files a 3D character folder may hold (`<name>.vrma`): one per mood,
/// plus `walk`, played while the character is dragged sideways.
const MOTION_MOODS: [&str; 7] = ["idle", "working", "done", "ask", "error", "pet", "walk"];

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CharacterKind {
    Sprite,
    Vrm,
}

#[derive(Debug, Clone, Serialize)]
pub struct UserCharacter {
    /// `user:<entry name>`, the value stored in settings.
    pub id: String,
    /// Shown on the card: the folder name, or the file name without `.vrm`.
    pub name: String,
    pub kind: CharacterKind,
    /// 2D only: state → image file used for it.
    pub sprites: BTreeMap<String, String>,
    /// 3D only: moods with a motion file in the character's folder.
    pub motions: Vec<String>,
    /// Changes whenever a file the character uses changes, so a preview knows
    /// to reload.
    pub stamp: String,
    /// The gallery id when the character was installed from the gallery
    /// (`manifest.json` in its folder, see `mate_gallery`).
    pub gallery_id: Option<String>,
}

/// Written into a character folder installed from the gallery. Its presence
/// tells the character apart from one the user made, whatever the folder is
/// renamed to.
pub(crate) const GALLERY_META: &str = "manifest.json";

/// Gallery id recorded in `dir`, if the character came from the gallery.
pub(crate) fn gallery_id(dir: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Meta {
        id: String,
    }
    let text = std::fs::read_to_string(dir.join(GALLERY_META)).ok()?;
    serde_json::from_str::<Meta>(&text).ok().map(|m| m.id)
}

pub(crate) fn characters_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("agent-toast")
        .join("characters")
}

/// True for `user:<name>` where `name` is a plain file or folder name.
pub fn is_user_id(id: &str) -> bool {
    entry_name(id).is_some()
}

pub(crate) fn entry_name(id: &str) -> Option<&str> {
    let name = id.strip_prefix(USER_PREFIX)?;
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) => Some(name),
        _ => None,
    }
}

fn is_vrm(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("vrm"))
}

/// The model of a 3D character folder: its first `.vrm` by name.
pub(crate) fn vrm_in(dir: &Path) -> Option<PathBuf> {
    let mut models: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_vrm(path))
        .collect();
    models.sort();
    models.into_iter().next()
}

/// The model file a 3D character `entry` (a folder or a bare `.vrm`) draws.
fn model_of(entry: &Path) -> Option<PathBuf> {
    entry.is_dir().then(|| vrm_in(entry)).flatten()
}

/// `name`, or `name (2)`, `name (3)`, ... when an entry of that name exists.
pub(crate) fn free_folder(dir: &Path, name: &str) -> Result<String, String> {
    std::iter::once(name.to_string())
        .chain((2..100).map(|n| format!("{name} ({n})")))
        .find(|candidate| !dir.join(candidate).exists())
        .ok_or_else(|| format!("no free folder name for {name}"))
}

/// Moves each bare `.vrm` in `dir` into a new folder named after it
/// (`Model.vrm` → `Model/Model.vrm`, or `Model (2)/` when `Model` is taken).
/// Returns `(old entry, new entry)` for every model moved. A model that
/// cannot be moved (locked by another program) stays where it is and is not
/// listed until a later pass manages it.
fn wrap_bare_models(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut models: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_vrm(path))
        .collect();
    models.sort();

    let mut moved = Vec::new();
    for model in models {
        let (Some(file), Some(stem)) = (
            model.file_name().and_then(|n| n.to_str()),
            model.file_stem().and_then(|n| n.to_str()),
        ) else {
            continue;
        };
        let result = free_folder(dir, stem).and_then(|folder| {
            let target = dir.join(&folder);
            std::fs::create_dir(&target).map_err(|e| e.to_string())?;
            std::fs::rename(&model, target.join(file)).map_err(|e| {
                let _ = std::fs::remove_dir(&target);
                e.to_string()
            })?;
            Ok(folder)
        });
        match result {
            Ok(folder) => moved.push((file.to_string(), folder)),
            Err(e) => log::warn!("[MATE] failed to move {file} into a folder: {e}"),
        }
    }
    moved
}

/// The selection to save after `moved`, when it named a model that moved.
fn moved_selection(selected: &str, moved: &[(String, String)]) -> Option<String> {
    let entry = entry_name(selected)?;
    moved
        .iter()
        .find(|(old, _)| old == entry)
        .map(|(_, new)| format!("{USER_PREFIX}{new}"))
}

/// Puts every bare `.vrm` of the characters folder into a folder of its own
/// and moves the saved selection along. Returns true when the selection
/// changed, so a running mate can be told to reload.
pub fn migrate_bare_models() -> bool {
    let moved = wrap_bare_models(&characters_dir());
    if moved.is_empty() {
        return false;
    }
    log::info!("[MATE] moved bare models into folders: {moved:?}");
    let Some(selected) = moved_selection(&crate::setup::read_mate_character(), &moved) else {
        return false;
    };
    match crate::setup::write_mate_character(&selected) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("[MATE] failed to follow the moved model in settings: {e}");
            false
        }
    }
}

fn motion_file(dir: &Path, mood: &str) -> PathBuf {
    dir.join(format!("{mood}.vrma"))
}

/// Image file for `state` in a character folder, picked by `SPRITE_EXTS` order.
pub(crate) fn sprite_file(dir: &Path, state: &str) -> Option<String> {
    SPRITE_EXTS
        .iter()
        .map(|ext| format!("{state}.{ext}"))
        .find(|name| dir.join(name).is_file())
}

fn stamp(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| {
            let meta = std::fs::metadata(p).ok();
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis());
            format!("{}-{modified}", meta.map_or(0, |m| m.len()))
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn scan(dir: &Path) -> Vec<UserCharacter> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<UserCharacter> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let file_name = path.file_name()?.to_str()?.to_string();
            if let Some(model) = path.is_dir().then(|| vrm_in(&path)).flatten() {
                let motions: Vec<String> = MOTION_MOODS
                    .iter()
                    .filter(|mood| motion_file(&path, mood).is_file())
                    .map(|mood| mood.to_string())
                    .collect();
                // Motion files count toward the stamp so adding one reloads the model
                let files: Vec<PathBuf> = std::iter::once(model)
                    .chain(motions.iter().map(|mood| motion_file(&path, mood)))
                    .collect();
                Some(UserCharacter {
                    id: format!("{USER_PREFIX}{file_name}"),
                    name: file_name,
                    kind: CharacterKind::Vrm,
                    sprites: BTreeMap::new(),
                    motions,
                    stamp: stamp(&files),
                    gallery_id: gallery_id(&path),
                })
            } else if path.is_dir() {
                let sprites: BTreeMap<String, String> = SPRITE_STATES
                    .iter()
                    .filter_map(|state| Some((state.to_string(), sprite_file(&path, state)?)))
                    .collect();
                if !sprites.contains_key("idle") {
                    return None;
                }
                let files: Vec<PathBuf> = sprites.values().map(|f| path.join(f)).collect();
                Some(UserCharacter {
                    id: format!("{USER_PREFIX}{file_name}"),
                    name: file_name,
                    kind: CharacterKind::Sprite,
                    stamp: stamp(&files),
                    sprites,
                    motions: Vec::new(),
                    gallery_id: gallery_id(&path),
                })
            } else {
                None
            }
        })
        .collect();
    found.sort_by_key(|c| c.name.to_lowercase());
    found
}

fn read_bytes(path: &Path) -> Result<tauri::ipc::Response, String> {
    std::fs::read(path)
        .map(tauri::ipc::Response::new)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Every usable user character, sorted by name. The settings window polls this
/// while the mate tab is open, so it only lists the folder and stats files,
/// plus moving a bare `.vrm` dropped in meanwhile into a folder.
#[tauri::command]
pub fn list_mate_characters(app: tauri::AppHandle) -> Vec<UserCharacter> {
    if migrate_bare_models() {
        crate::mate::reload_appearance(&app);
    }
    scan(&characters_dir())
}

/// Bytes of one image of a 2D user character.
#[tauri::command]
pub async fn read_mate_sprite(id: String, state: String) -> Result<tauri::ipc::Response, String> {
    if !SPRITE_STATES.contains(&state.as_str()) {
        return Err(format!("unknown state: {state}"));
    }
    let dir = characters_dir().join(entry_name(&id).ok_or("not a user character")?);
    let file = sprite_file(&dir, &state).ok_or_else(|| format!("{id} has no {state} image"))?;
    read_bytes(&dir.join(file))
}

/// Bytes of a 3D user character's model.
#[tauri::command]
pub async fn read_mate_vrm(id: String) -> Result<tauri::ipc::Response, String> {
    let entry = characters_dir().join(entry_name(&id).ok_or("not a user character")?);
    let model = model_of(&entry).ok_or_else(|| format!("{id} is not a 3D character"))?;
    read_bytes(&model)
}

/// Bytes of a 3D user character's motion file for `mood`. An error means "no
/// file for this mood", and the character falls back to its idle motion.
/// `mood` is checked against the fixed list, so it can never name a path.
#[tauri::command]
pub async fn read_mate_motion(id: String, mood: String) -> Result<tauri::ipc::Response, String> {
    if !MOTION_MOODS.contains(&mood.as_str()) {
        return Err(format!("unknown mood: {mood}"));
    }
    let dir = characters_dir().join(entry_name(&id).ok_or("not a user character")?);
    read_bytes(&motion_file(&dir, &mood))
}

/// Guide left in the characters folder, so the naming rules can be read where
/// the files go. Anything that is neither a folder nor a `.vrm` is skipped by
/// `scan`, so it never shows up as a character.
const README_NAME: &str = "README.txt";
const README_TEXT: &str = include_str!("mate_characters_readme.txt");

/// Rewritten on every open rather than only when missing, so the guide follows
/// the rules of the running version. The BOM keeps Notepad from reading the
/// Korean half in the system codepage.
fn write_readme(dir: &Path) -> std::io::Result<()> {
    std::fs::write(dir.join(README_NAME), format!("\u{feff}{README_TEXT}"))
}

/// Absolute path of the characters folder, written into the character-making
/// prompt so an agent that can write files saves straight into it.
#[tauri::command]
pub fn mate_characters_dir() -> String {
    characters_dir().to_string_lossy().into_owned()
}

/// Show the characters folder in Explorer, creating it on first use.
#[tauri::command]
pub fn open_mate_characters_dir() -> Result<(), String> {
    let dir = characters_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // The guide is a convenience: the folder still opens without it
    if let Err(e) = write_readme(&dir) {
        log::warn!("[MATE] failed to write {README_NAME}: {e}");
    }
    open::that(&dir).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fresh empty folder under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "agent-toast-mate-characters-{tag}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn touch(&self, rel: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn user_ids_name_one_entry_of_the_folder_only() {
        assert!(is_user_id("user:내캐릭터"));
        assert!(is_user_id("user:Model.vrm"));
        assert!(!is_user_id("toast"));
        assert!(!is_user_id("user:"));
        assert!(!is_user_id("user:.."));
        assert!(!is_user_id("user:a/b"));
        assert!(!is_user_id("user:a\\b"));
        assert!(!is_user_id("user:C:\\Windows"));
    }

    #[test]
    fn a_gallery_manifest_marks_the_character_with_its_id() {
        let dir = TempDir::new("gallery-id");
        dir.touch("Mine/idle.png");
        dir.touch("Got/idle.png");
        std::fs::write(dir.0.join("Got").join(GALLERY_META), r#"{"id":"42"}"#).unwrap();

        let ids: Vec<_> = scan(&dir.0)
            .into_iter()
            .map(|c| (c.name, c.gallery_id))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("Got".to_string(), Some("42".to_string())),
                ("Mine".to_string(), None)
            ]
        );
    }

    #[test]
    fn a_folder_with_idle_is_a_2d_character_and_a_vrm_is_a_3d_one() {
        let dir = TempDir::new("scan");
        dir.touch("Cat/idle.gif");
        dir.touch("Cat/done.webp");
        dir.touch("Cat/notes.txt");
        dir.touch("Model/Model.VRM");
        dir.touch("readme.txt");

        let found = scan(&dir.0);
        let summary: Vec<_> = found
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str(), c.kind))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("user:Cat", "Cat", CharacterKind::Sprite),
                ("user:Model", "Model", CharacterKind::Vrm),
            ]
        );
        let sprites: Vec<_> = found[0].sprites.iter().collect();
        assert_eq!(
            sprites,
            vec![
                (&"done".to_string(), &"done.webp".to_string()),
                (&"idle".to_string(), &"idle.gif".to_string()),
            ]
        );
    }

    #[test]
    fn a_folder_without_idle_is_left_out() {
        let dir = TempDir::new("no-idle");
        dir.touch("WIP/done.webp");
        assert!(scan(&dir.0).is_empty());
    }

    #[test]
    fn webp_wins_over_png_and_gif_for_the_same_state() {
        let dir = TempDir::new("ext-order");
        dir.touch("Cat/idle.gif");
        dir.touch("Cat/idle.png");
        dir.touch("Cat/idle.webp");
        dir.touch("Cat/ask.gif");
        dir.touch("Cat/ask.png");
        let sprites = &scan(&dir.0)[0].sprites;
        assert_eq!(sprites["idle"], "idle.webp");
        assert_eq!(sprites["ask"], "ask.png");
    }

    #[test]
    fn a_missing_folder_lists_nothing() {
        assert!(scan(Path::new("Z:\\does\\not\\exist")).is_empty());
    }

    #[test]
    fn a_folder_with_a_model_is_a_3d_character_with_its_motions() {
        let dir = TempDir::new("vrm-folder");
        dir.touch("Model/Model.vrm");
        dir.touch("Model/done.vrma");
        dir.touch("Model/ask.vrma");
        dir.touch("Model/ask.orig.vrma");
        // A model wins over an idle image in the same folder
        dir.touch("Model/idle.png");

        let found = scan(&dir.0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "user:Model");
        assert_eq!(found[0].kind, CharacterKind::Vrm);
        assert_eq!(found[0].motions, vec!["done", "ask"]);
        assert!(found[0].sprites.is_empty());
        assert_eq!(
            model_of(&dir.0.join("Model")),
            Some(dir.0.join("Model/Model.vrm"))
        );
    }

    #[test]
    fn a_bare_model_file_is_not_a_character() {
        let dir = TempDir::new("bare-vrm");
        dir.touch("Model.vrm");
        assert!(scan(&dir.0).is_empty());
    }

    #[test]
    fn a_bare_model_is_moved_into_a_folder_of_its_name() {
        let dir = TempDir::new("wrap");
        dir.touch("Model.vrm");
        // Motions lying next to a bare model were never read; they stay put
        dir.touch("done.vrma");
        // A taken name gets a number, and the existing folder is left alone
        dir.touch("Taken.vrm");
        dir.touch("Taken/idle.png");

        let moved = wrap_bare_models(&dir.0);
        assert_eq!(
            moved,
            vec![
                ("Model.vrm".to_string(), "Model".to_string()),
                ("Taken.vrm".to_string(), "Taken (2)".to_string()),
            ]
        );
        assert!(dir.0.join("Model/Model.vrm").is_file());
        assert!(dir.0.join("Taken (2)/Taken.vrm").is_file());
        assert!(dir.0.join("done.vrma").is_file());
        let ids: Vec<_> = scan(&dir.0).into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["user:Model", "user:Taken", "user:Taken (2)"]);
        // Nothing left to move on the next pass
        assert!(wrap_bare_models(&dir.0).is_empty());
    }

    #[test]
    fn a_selection_follows_its_moved_model() {
        let moved = vec![("Model.vrm".to_string(), "Model (2)".to_string())];
        assert_eq!(
            moved_selection("user:Model.vrm", &moved).as_deref(),
            Some("user:Model (2)")
        );
        assert_eq!(moved_selection("user:Other.vrm", &moved), None);
        assert_eq!(moved_selection("toast", &moved), None);
    }

    #[test]
    fn the_readme_replaces_an_older_one_and_is_not_a_character() {
        let dir = TempDir::new("readme");
        dir.touch("README.txt");
        dir.touch("Cat/idle.png");

        write_readme(&dir.0).unwrap();

        let written = std::fs::read_to_string(dir.0.join(README_NAME)).unwrap();
        assert_eq!(written.strip_prefix('\u{feff}'), Some(README_TEXT));
        let names: Vec<_> = scan(&dir.0).into_iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["Cat"]);
    }

    /// The guide lists file names by hand. A state or format added to the
    /// scanner without touching the guide fails here.
    #[test]
    fn the_readme_names_every_file_the_scanner_reads() {
        for state in SPRITE_STATES {
            assert!(README_TEXT.contains(&format!("{state}.webp")), "{state}");
        }
        for mood in MOTION_MOODS {
            assert!(README_TEXT.contains(&format!("{mood}.vrma")), "{mood}");
        }
        for ext in SPRITE_EXTS {
            assert!(README_TEXT.contains(ext), "{ext}");
        }
    }

    #[test]
    fn adding_a_motion_changes_a_3d_characters_stamp() {
        let dir = TempDir::new("motion-stamp");
        dir.touch("Model/Model.vrm");
        let before = scan(&dir.0)[0].stamp.clone();
        dir.touch("Model/done.vrma");
        let after = scan(&dir.0)[0].stamp.clone();
        assert_ne!(before, after);
    }
}
