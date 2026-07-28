use crate::action::Action;
use crate::geom::Point;
use crate::model::{Gesture, Stroke};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A single labeled training example: the label it's stored under, the
/// `Action` it triggers when recognized, and the gesture drawn for it.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateSample {
    pub label: String,
    pub action: Action,
    pub gesture: Gesture,
    pub source: SampleSource,
}

/// Where a template sample came from: a bundled canonical preset, or the
/// user's own recording. Preset samples seed a working keyboard; User
/// samples are what the quality checks judge a person's own consistency by.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SampleSource {
    Preset,
    #[default]
    User,
}

// ---- v1 on-disk format: char label, no stored action. Read-only — kept so
// the existing `user_templates.ron` (and any other old file) keeps loading
// losslessly. Nothing writes this format anymore; see `from_ron`/`to_ron`.

#[derive(Serialize, Deserialize)]
struct EntryV1 {
    label: char,
    strokes: Vec<Vec<[f32; 2]>>,
}

#[derive(Serialize, Deserialize)]
struct DocV1 {
    samples: Vec<EntryV1>,
}

// ---- v2 on-disk format: string label + explicit action. Always written.

#[derive(Serialize, Deserialize)]
struct EntryV2 {
    label: String,
    action: Action,
    strokes: Vec<Vec<[f32; 2]>>,
}

#[derive(Serialize, Deserialize)]
struct DocV2 {
    version: u32,
    samples: Vec<EntryV2>,
}

// ---- v3 on-disk format: adds sample provenance (`SampleSource`). Always
// written now; v2/v1 remain read-only fallbacks (see `from_ron`).

#[derive(Serialize, Deserialize)]
struct EntryV3 {
    label: String,
    action: Action,
    #[serde(default)]
    source: SampleSource,
    strokes: Vec<Vec<[f32; 2]>>,
}

#[derive(Serialize, Deserialize)]
struct DocV3 {
    version: u32,
    samples: Vec<EntryV3>,
}

fn strokes_to_gesture(strokes: &[Vec<[f32; 2]>]) -> Gesture {
    Gesture {
        strokes: strokes
            .iter()
            .map(|s| Stroke { points: s.iter().map(|&[x, y]| Point { x, y }).collect() })
            .collect(),
    }
}

fn gesture_to_strokes(g: &Gesture) -> Vec<Vec<[f32; 2]>> {
    g.strokes
        .iter()
        .map(|s| s.points.iter().map(|p| [p.x, p.y]).collect())
        .collect()
}

/// v1 migration rule: a bare `char` label carried no explicit action.
/// Backspace's label maps to the backspace key; every other label —
/// including `' '`, which becomes `Action::Text(" ")` — types its own text.
fn implicit_action(label: char) -> Action {
    match label {
        '\u{8}' => Action::Key(0x08),
        c => Action::Text(c.to_string()),
    }
}

/// Always serializes the current (v3) format.
pub fn to_ron(samples: &[TemplateSample]) -> String {
    let doc = DocV3 {
        version: 3,
        samples: samples
            .iter()
            .map(|s| EntryV3 {
                label: s.label.clone(),
                action: s.action.clone(),
                source: s.source,
                strokes: gesture_to_strokes(&s.gesture),
            })
            .collect(),
    };
    ron::ser::to_string_pretty(&doc, ron::ser::PrettyConfig::default())
        .unwrap_or_else(|_| "(version: 3, samples: [])".to_string())
}

/// Parses a template document. Tries the current v3 format first; on
/// failure, falls back to v2 (string label + explicit action, no
/// provenance -- defaults every sample to `SampleSource::User`), then to
/// the legacy v1 format (char label, implicit action, also defaults to
/// `User`) so old files -- like the user's real `user_templates.ron` --
/// keep loading losslessly. If none parse, the v3 error is returned, since
/// v3 is the format we actually expect on disk going forward.
pub fn from_ron(s: &str) -> Result<Vec<TemplateSample>, ron::error::SpannedError> {
    match ron::from_str::<DocV3>(s) {
        Ok(doc) => Ok(doc
            .samples
            .into_iter()
            .map(|e| TemplateSample {
                label: e.label,
                action: e.action,
                gesture: strokes_to_gesture(&e.strokes),
                source: e.source,
            })
            .collect()),
        Err(v3_err) => match ron::from_str::<DocV2>(s) {
            Ok(doc) => Ok(doc
                .samples
                .into_iter()
                .map(|e| TemplateSample {
                    label: e.label,
                    action: e.action,
                    gesture: strokes_to_gesture(&e.strokes),
                    source: SampleSource::User,
                })
                .collect()),
            Err(_v2_err) => match ron::from_str::<DocV1>(s) {
                Ok(doc) => Ok(doc
                    .samples
                    .into_iter()
                    .map(|e| TemplateSample {
                        label: e.label.to_string(),
                        action: implicit_action(e.label),
                        gesture: strokes_to_gesture(&e.strokes),
                        source: SampleSource::User,
                    })
                    .collect()),
                Err(_v1_err) => Err(v3_err),
            },
        },
    }
}

/// Loads `path`, tolerating three very different kinds of "nothing there":
/// a missing file (normal on first run -- silently `Vec::new()`, same as
/// always), an existing file that can't even be read as a string
/// (abnormal -- invalid UTF-8 from a torn write, permission denied), and
/// an existing-and-readable-but-unparseable file (abnormal -- corruption,
/// a bad hand-edit). The three used to be indistinguishable to every
/// caller. That was fine while nothing ever called `store::save` from a
/// live UI; now that the Characters page does (Task 16), any of the
/// abnormal cases silently returning empty is a trap: a subsequent
/// mutation would `save` that near-empty vec straight over the user's
/// real templates. `load` still returns `Vec::new()` for both abnormal
/// cases too (every caller's contract is unchanged -- always get *a*
/// `Vec` back, never a `Result` to handle), but first backs the original
/// file up to `{path}.corrupt.bak` (see `backup_corrupt`) and logs
/// loudly, so the original bytes survive whatever the caller does next.
/// Only a genuinely missing file (`ErrorKind::NotFound`) stays silent --
/// that one is the expected first-run case, not a sign of a problem.
pub fn load(path: impl AsRef<Path>) -> Vec<TemplateSample> {
    let path = path.as_ref();
    match std::fs::read_to_string(path) {
        Ok(s) => match from_ron(&s) {
            Ok(samples) => samples,
            Err(e) => {
                crate::logging::log(&format!(
                    "store::load: {} exists but failed to parse ({e}) -- \
                     backing up the original before returning an empty template set",
                    path.display()
                ));
                backup_corrupt(path);
                Vec::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            crate::logging::log(&format!(
                "store::load: {} exists but could not be read ({e}) -- backing up and starting empty",
                path.display()
            ));
            backup_corrupt(path);
            Vec::new()
        }
    }
}

/// Copy a corrupt/unreadable/unparseable template file aside to
/// `{path}.corrupt.bak`, or `{path}.corrupt.bak2`, `.corrupt.bak3`, ... if
/// that name is already taken -- so a second bad load (e.g. two failed
/// launches in a row) never overwrites an earlier backup, and whoever
/// finds it can recover the original content by hand. Best-effort: a
/// failure here only means the corrupt copy isn't preserved, so it's
/// logged rather than propagated (the caller -- `load` -- has no `Result`
/// to report through anyway, by design; see `load`'s doc comment).
fn backup_corrupt(path: &Path) {
    let mut backup = PathBuf::from(format!("{}.corrupt.bak", path.display()));
    let mut suffix = 2;
    while backup.exists() {
        backup = PathBuf::from(format!("{}.corrupt.bak{suffix}", path.display()));
        suffix += 1;
    }
    match std::fs::copy(path, &backup) {
        Ok(_) => crate::logging::log(&format!("store::load: backed up corrupt file to {}", backup.display())),
        Err(e) => crate::logging::log(&format!(
            "store::load: failed to back up corrupt file {} to {}: {e}",
            path.display(),
            backup.display()
        )),
    }
}

/// Atomic save: write `<path>.tmp`, then rename over the destination (same
/// pattern as `Config::save`; rename replaces the destination file on
/// Windows, so this never needs a `remove_file` first). Without this, a
/// crash/power-loss mid-`fs::write` -- or two overlapping saves -- could
/// leave `path` truncated or torn; the temp file only ever replaces `path`
/// once it's fully written.
pub fn save(path: impl AsRef<Path>, samples: &[TemplateSample]) -> std::io::Result<()> {
    let path = path.as_ref();
    let s = to_ron(samples);
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, path)
}

/// Feed for `DollarP::from_samples`.
pub fn pairs(samples: &[TemplateSample]) -> Vec<(String, Gesture)> {
    samples.iter().map(|s| (s.label.clone(), s.gesture.clone())).collect()
}

/// label -> action, first sample of a label wins.
pub fn action_map(samples: &[TemplateSample]) -> std::collections::HashMap<String, Action> {
    let mut map = std::collections::HashMap::new();
    for s in samples {
        map.entry(s.label.clone()).or_insert_with(|| s.action.clone());
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> Gesture {
        Gesture { strokes: vec![
            Stroke { points: vec![Point { x: 0.1, y: 0.2 }, Point { x: 0.3, y: 0.4 }] },
            Stroke { points: vec![Point { x: 0.5, y: 0.6 }] },
        ]}
    }

    #[test]
    fn round_trips_through_ron() {
        let mk = |label: &str| TemplateSample { label: label.to_string(), action: Action::Text(label.to_string()), gesture: g(), source: SampleSource::User };
        let samples = vec![mk("a"), mk("a"), mk("b")];
        let s = to_ron(&samples);
        let back = from_ron(&s).expect("parse");
        assert_eq!(back.len(), 3);
        assert_eq!(back[0].label, "a");
        assert_eq!(back[0].gesture.strokes.len(), 2);
        assert_eq!(back[0].gesture.strokes[0].points[1], Point { x: 0.3, y: 0.4 });
    }

    #[test]
    fn load_missing_file_is_empty() {
        assert!(load("definitely_no_such_file_xyz.ron").is_empty());
    }

    #[test]
    fn save_is_atomic_and_leaves_no_tmp_file() {
        // Save must fully replace whatever was already on disk (not merge
        // or partially overwrite it), and must never leave the `.tmp`
        // scratch file behind once it returns -- only the OS temp dir is
        // touched, never the repo.
        let (path, path_str) = unique_temp_ron_path("atomic_save");
        std::fs::write(&path, "PRIOR_CONTENT_MARKER this is not valid ron")
            .expect("write prior content");

        let samples = vec![TemplateSample {
            label: "atomic_test_label".to_string(),
            action: Action::Text("atomic_test_label".to_string()),
            gesture: g(),
            source: SampleSource::User,
        }];
        save(&path_str, &samples).expect("save");

        let on_disk = std::fs::read_to_string(&path).expect("saved file is readable");
        assert!(on_disk.contains("atomic_test_label"), "new content must be fully present");
        assert!(!on_disk.contains("PRIOR_CONTENT_MARKER"), "old content must be fully gone");

        let tmp_path = format!("{path_str}.tmp");
        assert!(!std::path::Path::new(&tmp_path).exists(), "no .tmp file should remain after save");

        let _ = std::fs::remove_file(&path);
    }

    /// Unique-per-call `(PathBuf, String-form)` pair in the OS temp dir for
    /// the `load` corrupt/unreadable-file tests below -- never the repo
    /// root, let alone a real `user_templates.ron`. PID + nanosecond
    /// timestamp keeps it unique across parallel/repeated test runs.
    fn unique_temp_ron_path(tag: &str) -> (std::path::PathBuf, String) {
        let unique = format!(
            "{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(format!("handwriting_store_test_{tag}_{unique}.ron"));
        let path_str = path.to_str().expect("temp path is valid UTF-8").to_string();
        (path, path_str)
    }

    /// Shared assertions for both "bad file" tests: `load` returns empty,
    /// the original file is byte-for-byte untouched, and a byte-identical
    /// `{path}.corrupt.bak` now exists. Cleans up both temp files itself.
    fn assert_backs_up_and_loads_empty(path: &std::path::Path, path_str: &str, original_bytes: &[u8]) {
        let backup_str = format!("{path_str}.corrupt.bak");

        let samples = load(path_str);
        assert!(samples.is_empty(), "bad file should load as empty, not panic or guess");

        let original_after = std::fs::read(path).expect("original file still readable");
        assert_eq!(original_after, original_bytes, "load must not modify the original file");

        let backup_bytes = std::fs::read(&backup_str).expect("backup file was created");
        assert_eq!(backup_bytes, original_bytes, "backup must be byte-identical to the original");

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(&backup_str);
    }

    #[test]
    fn load_backs_up_and_returns_empty_on_corrupt_file() {
        // Valid UTF-8, readable, but not valid RON -- the "bad hand-edit /
        // torn write that still decodes as text" case.
        let (path, path_str) = unique_temp_ron_path("corrupt");
        let garbage = b"this is not valid ron at all {{{ )) ??";
        std::fs::write(&path, garbage).expect("write garbage file");

        assert_backs_up_and_loads_empty(&path, &path_str, garbage);
    }

    #[test]
    fn load_backs_up_and_returns_empty_on_non_utf8_file() {
        // Bytes that are not valid UTF-8 at all, e.g. a torn write mid
        // multi-byte sequence -- `read_to_string` fails before `from_ron`
        // ever runs, which used to fall into the same silent-empty arm as
        // a genuinely missing file.
        let (path, path_str) = unique_temp_ron_path("nonutf8");
        let garbage: &[u8] = &[0xFF, 0xFE, 0x80];
        std::fs::write(&path, garbage).expect("write non-UTF-8 file");

        assert_backs_up_and_loads_empty(&path, &path_str, garbage);
    }

    #[test]
    fn v1_file_loads_with_implicit_actions() {
        // Point pairs use RON tuple syntax `(x, y)` — that's what a `[f32; 2]`
        // actually (de)serializes as (confirmed against the real, hand-written
        // `user_templates.ron`, which stores points the same way), not `[x, y]`.
        let v1 = r#"(samples: [
            (label: 'a', strokes: [[(0.1, 0.2), (0.3, 0.4)]]),
            (label: '\u{8}', strokes: [[(0.5, 0.5), (0.6, 0.5)]]),
        ])"#;
        let out = from_ron(v1).expect("v1 parse");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].label, "a");
        assert_eq!(out[0].action, Action::Text("a".into()));
        assert_eq!(out[1].action, Action::Key(0x08));
        assert_eq!(out[0].gesture.strokes[0].points[1], Point { x: 0.3, y: 0.4 });
    }

    #[test]
    fn v3_round_trip_preserves_actions() {
        let samples = vec![TemplateSample {
            label: "check".into(),
            action: Action::Key(0x0D),
            gesture: g(),
            source: SampleSource::User,
        }];
        let s = to_ron(&samples);
        assert!(s.contains("version: 3"));
        let back = from_ron(&s).expect("v3 parse");
        assert_eq!(back, samples);
    }

    #[test]
    fn action_map_first_sample_wins() {
        let mk = |label: &str, action: Action| TemplateSample { label: label.into(), action, gesture: g(), source: SampleSource::User };
        let samples = vec![mk("a", Action::Text("a".into())), mk("a", Action::Key(0x0D))];
        let m = action_map(&samples);
        assert_eq!(m["a"], Action::Text("a".into()));
    }

    #[test]
    fn v3_round_trip_preserves_source() {
        let s = vec![
            TemplateSample { label: "a".into(), action: Action::Text("a".into()), gesture: g(), source: SampleSource::Preset },
            TemplateSample { label: "a".into(), action: Action::Text("a".into()), gesture: g(), source: SampleSource::User },
        ];
        let ron = to_ron(&s);
        assert!(ron.contains("version: 3"));
        let back = from_ron(&ron).expect("v3 parse");
        assert_eq!(back, s);
    }

    #[test]
    fn v2_file_loads_as_user_source() {
        // v2 doc (no source field) must default every sample to User.
        let v2 = r#"(version: 2, samples: [(label: "a", action: Text("a"), strokes: [[(0.1,0.2),(0.3,0.4)]])])"#;
        let out = from_ron(v2).expect("v2 parse");
        assert_eq!(out[0].source, SampleSource::User);
    }

    #[test]
    fn v1_file_loads_as_user_source() {
        let v1 = r#"(samples: [(label: 'a', strokes: [[(0.1, 0.2), (0.3, 0.4)]])])"#;
        let out = from_ron(v1).expect("v1 parse");
        assert_eq!(out[0].source, SampleSource::User);
    }
}
