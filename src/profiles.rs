#![cfg(windows)]
//! Named, reversible setup snapshots: a profile bundles the recognizer's
//! templates and `RecognitionConfig` under a user-chosen display name, so
//! switching between (say) a "Block Print" setup and a "Cursive" setup is a
//! single load instead of hand-recreating both by hand.
//!
//! On disk each profile is one `<id>.ron` file under a directory (normally
//! `paths::profiles_dir()`), where `<id>` is a filesystem-safe `slug` of the
//! display name. `autosave_before_switch` writes to the reserved id
//! `__autosave` -- never derivable from a user's own display name (see
//! `slug`) -- so the setup in place right before a switch can always be
//! recovered even if the user never explicitly saved it.

use crate::config::RecognitionConfig;
use crate::paths;
use crate::recognizer::store::{self, TemplateSample};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// The id reserved for `autosave_before_switch`'s snapshot. `slug` can never
/// produce this string from a user-typed display name -- underscores are
/// stripped to `-`, not kept -- so it never collides with a real save (see
/// `allocate_id`, which still guards it defensively).
const RESERVED_AUTOSAVE_ID: &str = "__autosave";

const MAX_SLUG_LEN: usize = 48;

/// Windows reserved device names (case-insensitive, with or without an
/// extension) that are unsafe as a bare filename stem.
const RESERVED_DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A loaded profile: everything needed to restore a setup in one shot.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub display_name: String,
    pub templates: Vec<TemplateSample>,
    pub recognition: RecognitionConfig,
}

/// Lightweight listing entry -- enough to populate a picker without parsing
/// every profile's full template set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileMeta {
    pub id: String,
    pub display_name: String,
}

/// On-disk shape. `templates_ron` is the exact string `store::to_ron`
/// produces / `store::from_ron` expects -- the v3 template format is
/// serialized exactly once, here, by delegating to it rather than
/// re-deriving `Serialize`/`Deserialize` on `TemplateSample` (which has
/// none; see `store.rs`).
#[derive(Serialize, Deserialize)]
struct ProfileDoc {
    version: u32,
    display_name: String,
    recognition: RecognitionConfig,
    templates_ron: String,
}

/// Turn a free-form display name into a filesystem- and traversal-safe id:
/// lowercased; every character outside `[a-z0-9]` (including `.`, `/`, `\`,
/// spaces, and any non-ASCII) becomes `-`; runs of `-` collapse to one;
/// leading/trailing `-` are trimmed; the result is capped to
/// [`MAX_SLUG_LEN`] chars; and if what's left case-insensitively matches a
/// Windows reserved device name (`CON`, `COM1`, ...), it's prefixed with
/// `p-`. An empty result (e.g. from a name that's all punctuation) falls
/// back to `"profile"`.
///
/// Because every non-alphanumeric character -- including `_` -- maps to
/// `-`, this can never produce the literal reserved id `__autosave`
/// (`slug("__autosave") == "autosave"`, not `"__autosave"`), so a user
/// naming a profile "autosave" or "__autosave" just gets an ordinary,
/// distinct profile.
pub fn slug(display_name: &str) -> String {
    let mapped: String = display_name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();

    let mut collapsed = String::with_capacity(mapped.len());
    let mut prev_dash = false;
    for c in mapped.chars() {
        if c == '-' {
            if !prev_dash {
                collapsed.push('-');
            }
            prev_dash = true;
        } else {
            collapsed.push(c);
            prev_dash = false;
        }
    }

    let mut s = collapsed.trim_matches('-').to_string();
    if s.is_empty() {
        s = "profile".to_string();
    }
    if s.len() > MAX_SLUG_LEN {
        s.truncate(MAX_SLUG_LEN);
        s = s.trim_end_matches('-').to_string();
        if s.is_empty() {
            s = "profile".to_string();
        }
    }
    if RESERVED_DEVICE_NAMES.contains(&s.to_uppercase().as_str()) {
        s = format!("p-{s}");
    }
    s
}

/// True iff `id` is safe to join onto a directory as `<id>.ron`: a single
/// normal path component, with no separators and no `..`. This is what
/// stands between a caller-supplied `id` (unlike `slug`'s output, never
/// guaranteed sanitized) and a path-traversal escape out of `dir` -- e.g.
/// `id = "../../../secrets"` or `id = "..\\..\\config"`. Every function that
/// joins a raw, externally-supplied `id` into a filesystem path must check
/// this first and refuse to touch the filesystem at all if it's `false`.
///
/// The `Path::components()` check alone already rejects `..` and any
/// multi-component path, but the explicit substring checks are kept as a
/// belt-and-suspenders guard against platform-specific parsing quirks (e.g.
/// a lone trailing `\` or forward-slash-vs-backslash differences between
/// how `Path` parses on the build platform vs. Windows at runtime).
///
/// Both `RESERVED_AUTOSAVE_ID` (`"__autosave"`) and any real `slug()` output
/// pass: neither ever contains `/`, `\`, or `..`, and both are exactly one
/// `Normal` path component.
fn is_safe_id(id: &str) -> bool {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return false;
    }
    let mut components = Path::new(id).components();
    matches!(components.next(), Some(std::path::Component::Normal(_))) && components.next().is_none()
}

/// Reads and parses `<dir>/<id>.ron` into its raw on-disk shape, tolerating
/// the same three kinds of "nothing there" as `store::load`: a missing file
/// (expected, silent `None`), an unreadable file, and a readable-but-corrupt
/// one (both abnormal -- logged, `None`, never a panic, and the original
/// bytes are left untouched since profiles are never rewritten from a
/// partial read). An `id` that isn't a single safe path component (see
/// `is_safe_id`) is also treated as "nothing there": `None`, no filesystem
/// access at all -- this is what keeps a path-traversal `id` from escaping
/// `dir`.
fn read_doc(dir: &Path, id: &str) -> Option<ProfileDoc> {
    if !is_safe_id(id) {
        return None;
    }
    let path = dir.join(format!("{id}.ron"));
    match std::fs::read_to_string(&path) {
        Ok(s) => match ron::from_str::<ProfileDoc>(&s) {
            Ok(doc) => Some(doc),
            Err(e) => {
                crate::logging::log(&format!(
                    "profiles: {} exists but failed to parse ({e})",
                    path.display()
                ));
                None
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            crate::logging::log(&format!(
                "profiles: {} exists but could not be read ({e})",
                path.display()
            ));
            None
        }
    }
}

/// Atomic write of `<dir>/<id>.ron` (write `.ron.tmp`, then rename over the
/// destination), mirroring `store::save`/`Config::save`.
fn write_profile_doc(
    dir: &Path,
    id: &str,
    display_name: &str,
    templates: &[TemplateSample],
    recognition: &RecognitionConfig,
) -> io::Result<()> {
    let _ = std::fs::create_dir_all(dir);
    let doc = ProfileDoc {
        version: 1,
        display_name: display_name.to_string(),
        recognition: recognition.clone(),
        templates_ron: store::to_ron(templates),
    };
    let s = ron::ser::to_string_pretty(&doc, ron::ser::PrettyConfig::default())
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let path = dir.join(format!("{id}.ron"));
    let tmp = dir.join(format!("{id}.ron.tmp"));
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, &path)
}

/// Find the next free suffix `{base}-{n}`, `{base}-{n+1}`, ... starting at
/// `start`: the first id that's either unused or already owns the same
/// `display_name` (so re-saving under the same name overwrites its own
/// slot instead of piling up siblings).
fn unique_suffixed(dir: &Path, base: &str, display_name: &str, start: u32) -> String {
    let mut n = start;
    loop {
        let candidate = format!("{base}-{n}");
        match read_doc(dir, &candidate) {
            None => return candidate,
            Some(doc) if doc.display_name == display_name => return candidate,
            Some(_) => n += 1,
        }
    }
}

/// Resolve the on-disk id `save_to` should use for `display_name`: the bare
/// `slug` if it's free or already this same profile; otherwise (a
/// *different* profile already owns that slug, or the slug happens to be
/// the reserved autosave id) the first free `-1`/`-2`/... suffix.
fn allocate_id(dir: &Path, base: &str, display_name: &str) -> String {
    if base == RESERVED_AUTOSAVE_ID {
        return unique_suffixed(dir, base, display_name, 1);
    }
    match read_doc(dir, base) {
        None => base.to_string(),
        Some(doc) if doc.display_name == display_name => base.to_string(),
        Some(_) => unique_suffixed(dir, base, display_name, 2),
    }
}

/// Save `display_name`'s templates + recognition config into `dir`, under an
/// id derived from `slug(display_name)` (deconflicted against any other
/// profile already using that slug; see `allocate_id`). Returns the id.
pub fn save_to(
    dir: impl AsRef<Path>,
    display_name: &str,
    templates: &[TemplateSample],
    recognition: &RecognitionConfig,
) -> io::Result<String> {
    let dir = dir.as_ref();
    let base = slug(display_name);
    let id = allocate_id(dir, &base, display_name);
    write_profile_doc(dir, &id, display_name, templates, recognition)?;
    Ok(id)
}

/// Load the profile stored at `<dir>/<id>.ron`. `None` for a missing file,
/// and also (logged, not panicking) for a file that exists but fails to
/// parse -- either the outer `ProfileDoc` or its embedded template payload.
pub fn load_from(dir: impl AsRef<Path>, id: &str) -> Option<Profile> {
    let dir = dir.as_ref();
    let doc = read_doc(dir, id)?;
    match store::from_ron(&doc.templates_ron) {
        Ok(templates) => Some(Profile { display_name: doc.display_name, templates, recognition: doc.recognition }),
        Err(e) => {
            crate::logging::log(&format!(
                "profiles: {}/{id}.ron templates payload failed to parse ({e})",
                dir.display()
            ));
            None
        }
    }
}

/// List every saved profile in `dir` (each `<id>.ron` other than the
/// reserved autosave slot, which is an internal restore point, not a
/// user-visible saved profile). Unreadable/corrupt files are skipped
/// (logged by `read_doc`), not surfaced as an error.
pub fn list_in(dir: impl AsRef<Path>) -> Vec<ProfileMeta> {
    let dir = dir.as_ref();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    let mut metas = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ron") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if id == RESERVED_AUTOSAVE_ID {
            continue;
        }
        if let Some(doc) = read_doc(dir, id) {
            metas.push(ProfileMeta { id: id.to_string(), display_name: doc.display_name });
        }
    }
    metas
}

/// Delete `<dir>/<id>.ron`. Idempotent: deleting an id that's already gone
/// is not an error (matches `Option`-returning `load_from`'s "missing is
/// normal" contract), but any other failure (permissions, etc.) propagates.
/// An `id` that isn't a single safe path component (see `is_safe_id`) is
/// treated the same as "already gone": `Ok(())`, no filesystem access at
/// all -- this is what keeps a path-traversal `id` from deleting anything
/// outside `dir`.
pub fn delete_in(dir: impl AsRef<Path>, id: &str) -> io::Result<()> {
    if !is_safe_id(id) {
        return Ok(());
    }
    let path = dir.as_ref().join(format!("{id}.ron"));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Best-effort snapshot of the current setup into the reserved `__autosave`
/// slot, overwriting whatever was there, right before switching to a
/// different profile -- so the setup in place before the switch is always
/// recoverable even if the user never explicitly saved it. Failures are
/// logged, not propagated: an autosave that didn't happen shouldn't block
/// the switch itself.
pub fn autosave_before_switch(dir: impl AsRef<Path>, templates: &[TemplateSample], recognition: &RecognitionConfig) {
    let dir = dir.as_ref();
    if let Err(e) = write_profile_doc(dir, RESERVED_AUTOSAVE_ID, "Autosave", templates, recognition) {
        crate::logging::log(&format!(
            "profiles::autosave_before_switch: failed to write autosave to {}: {e}",
            dir.display()
        ));
    }
}

/// Save under `%APPDATA%\TrackpadHandwriting\profiles`.
pub fn save(display_name: &str, templates: &[TemplateSample], recognition: &RecognitionConfig) -> io::Result<String> {
    save_to(paths::profiles_dir(), display_name, templates, recognition)
}

/// Load from `%APPDATA%\TrackpadHandwriting\profiles`.
pub fn load(id: &str) -> Option<Profile> {
    load_from(paths::profiles_dir(), id)
}

/// List profiles under `%APPDATA%\TrackpadHandwriting\profiles`.
pub fn list() -> Vec<ProfileMeta> {
    list_in(paths::profiles_dir())
}

/// Delete from `%APPDATA%\TrackpadHandwriting\profiles`.
pub fn delete(id: &str) -> io::Result<()> {
    delete_in(paths::profiles_dir(), id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Action;
    use crate::geom::Point;
    use crate::model::{Gesture, Stroke};
    use crate::recognizer::store::SampleSource;

    #[test]
    fn slug_sanitizes() {
        assert_eq!(slug("My Cursive v2"), "my-cursive-v2");
        assert_eq!(slug("../etc/passwd"), "etc-passwd"); // no traversal
        assert!(!slug("CON").eq_ignore_ascii_case("con")); // reserved-name deconflict
        assert_eq!(slug("__autosave"), "autosave"); // reserved id never produced from a name
    }

    fn sample(label: &str) -> TemplateSample {
        TemplateSample {
            label: label.to_string(),
            action: Action::Text(label.to_string()),
            gesture: Gesture {
                strokes: vec![Stroke {
                    points: vec![Point { x: 0.1, y: 0.2 }, Point { x: 0.3, y: 0.4 }],
                }],
            },
            source: SampleSource::User,
        }
    }

    #[test]
    fn save_load_round_trip_and_isolated_to_dir() {
        let dir = std::env::temp_dir().join(format!("hw_prof_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let samples = vec![sample("a")];
        let mut rec = RecognitionConfig::default();
        rec.reject_p = 0.42;
        let id = save_to(&dir, "My Set", &samples, &rec).unwrap();
        let p = load_from(&dir, &id).expect("loads");
        assert_eq!(p.display_name, "My Set");
        assert_eq!(p.recognition.reject_p, 0.42);
        assert_eq!(p.templates.len(), samples.len());
        assert!(list_in(&dir).iter().any(|m| m.id == id));
        delete_in(&dir, &id).unwrap();
        assert!(load_from(&dir, &id).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn autosave_before_switch_writes_reserved_and_restores() {
        let dir = std::env::temp_dir().join(format!("hw_prof_auto_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let before = vec![sample("b")];
        autosave_before_switch(&dir, &before, &RecognitionConfig::default());
        let restored = load_from(&dir, "__autosave").expect("autosave exists");
        assert_eq!(restored.templates.len(), before.len());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_profile_loads_none() {
        let dir = std::env::temp_dir().join(format!("hw_prof_missing_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load_from(&dir, "nope").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_to_deconflicts_same_slug_different_profiles() {
        let dir = std::env::temp_dir().join(format!("hw_prof_conflict_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = RecognitionConfig::default();
        let id_a = save_to(&dir, "Cool Setup!", &[sample("a")], &rec).unwrap();
        let id_b = save_to(&dir, "Cool Setup?", &[sample("b")], &rec).unwrap();
        assert_ne!(id_a, id_b, "different display names sharing a slug must not collide on disk");
        assert_eq!(load_from(&dir, &id_a).unwrap().display_name, "Cool Setup!");
        assert_eq!(load_from(&dir, &id_b).unwrap().display_name, "Cool Setup?");

        // Re-saving under the *same* display name overwrites in place rather
        // than piling up `-2`, `-3`, ... siblings.
        let id_a_again = save_to(&dir, "Cool Setup!", &[sample("a"), sample("a2")], &rec).unwrap();
        assert_eq!(id_a_again, id_a);
        assert_eq!(load_from(&dir, &id_a).unwrap().templates.len(), 2);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn is_safe_id_accepts_legit_ids_rejects_traversal() {
        // Legitimate ids: slug() output and the reserved autosave id.
        assert!(is_safe_id("my-cursive-v2"));
        assert!(is_safe_id(RESERVED_AUTOSAVE_ID));
        assert!(is_safe_id(&slug("Some Profile Name")));

        // Traversal / separator-bearing ids must all be rejected.
        assert!(!is_safe_id("../../../secrets"));
        assert!(!is_safe_id("..\\..\\config"));
        assert!(!is_safe_id("a/b"));
        assert!(!is_safe_id("a\\b"));
        assert!(!is_safe_id(".."));
        assert!(!is_safe_id(""));
    }

    #[test]
    fn load_from_rejects_traversal_ids() {
        let dir = std::env::temp_dir().join(format!("hw_prof_traversal_load_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // A real secret-like file *outside* `dir`, one level up, that a
        // successful traversal would reach via "../<sibling>/secret".
        let outside = dir.parent().unwrap().join(format!(
            "hw_prof_traversal_secret_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&outside).unwrap();
        let secret_path = outside.join("secrets.ron");
        std::fs::write(&secret_path, "should never be read via traversal").unwrap();

        let traversal_id = format!(
            "../hw_prof_traversal_secret_{}/secrets",
            std::process::id()
        );
        assert!(load_from(&dir, &traversal_id).is_none());
        assert!(load_from(&dir, "..\\..\\config").is_none());
        assert!(load_from(&dir, "a/b").is_none());

        // Nothing was created inside `dir` as a side effect of the attempt.
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        // The outside file is untouched.
        assert_eq!(std::fs::read_to_string(&secret_path).unwrap(), "should never be read via traversal");

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn delete_in_rejects_traversal_ids() {
        let dir = std::env::temp_dir().join(format!("hw_prof_traversal_delete_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // A real file *outside* `dir` that a successful traversal delete
        // would be able to remove.
        let outside = dir.parent().unwrap().join(format!(
            "hw_prof_traversal_delete_secret_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&outside).unwrap();
        let target_path = outside.join("config.ron");
        std::fs::write(&target_path, "must survive").unwrap();

        let traversal_id = format!(
            "../hw_prof_traversal_delete_secret_{}/config",
            std::process::id()
        );
        assert!(delete_in(&dir, &traversal_id).is_ok());
        assert!(delete_in(&dir, "..\\..\\config").is_ok());
        assert!(delete_in(&dir, "a/b").is_ok());

        // The outside file was never touched.
        assert!(target_path.exists());
        assert_eq!(std::fs::read_to_string(&target_path).unwrap(), "must survive");

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn guard_does_not_over_reject_legit_ids() {
        let dir = std::env::temp_dir().join(format!("hw_prof_guard_ok_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = RecognitionConfig::default();

        // A normal, real round-tripped id still loads fine after the guard.
        let id = save_to(&dir, "Guard OK", &[sample("a")], &rec).unwrap();
        assert!(load_from(&dir, &id).is_some());

        // The reserved literal "__autosave" id still loads fine too.
        autosave_before_switch(&dir, &[sample("b")], &rec);
        assert!(load_from(&dir, RESERVED_AUTOSAVE_ID).is_some());

        std::fs::remove_dir_all(&dir).ok();
    }
}
