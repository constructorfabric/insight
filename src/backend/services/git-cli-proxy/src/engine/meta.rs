use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoMeta {
    pub clone_url: String,
    pub tenant_id: String,
    pub source_id: String,
    pub last_fetched_at_epoch_s: u64,
    pub last_accessed_at_epoch_s: u64,
    pub size_bytes: u64,
    pub skeleton_bytes: u64,
    pub generation: u64,
    #[serde(default)]
    pub incarnation: String,
    #[serde(default, alias = "cred_fingerprint", deserialize_with = "one_or_many")]
    pub cred_fingerprints: Vec<String>,
    #[serde(default)]
    pub full_clone: bool,
    #[serde(
        default,
        deserialize_with = "empty_means_unknown",
        serialize_with = "unknown_as_empty"
    )]
    pub skeleton_packs: Option<Vec<String>>,
}

const META_FILE: &str = "meta.json";

const MAX_PROVEN_FINGERPRINTS: usize = 8;

fn one_or_many<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(single) => vec![single],
        OneOrMany::Many(many) => many,
    })
}

fn empty_means_unknown<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let packs = Vec::<String>::deserialize(deserializer)?;
    Ok((!packs.is_empty()).then_some(packs))
}

#[expect(
    clippy::ref_option,
    reason = "serde's serialize_with hands the field over by reference"
)]
fn unknown_as_empty<S>(packs: &Option<Vec<String>>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    packs.as_deref().unwrap_or_default().serialize(serializer)
}

// INVARIANT: every in-flight `store` gets its own tmp path; access bumps run under the read lock.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[must_use]
pub fn now_epoch_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl RepoMeta {
    #[must_use]
    pub fn load(entry_dir: &Path) -> Option<Self> {
        let bytes = std::fs::read(entry_dir.join(META_FILE)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    #[must_use]
    pub fn proven(&self, fingerprint: &str) -> bool {
        self.cred_fingerprints
            .iter()
            .any(|proof| proof == fingerprint)
    }

    #[must_use]
    pub fn proofs_with(previous: Option<&Self>, fingerprint: String) -> Vec<String> {
        let mut proofs: Vec<String> = previous
            .map(|meta| {
                meta.cred_fingerprints
                    .iter()
                    .filter(|proof| **proof != fingerprint)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        proofs.push(fingerprint);
        if proofs.len() > MAX_PROVEN_FINGERPRINTS {
            proofs.drain(..proofs.len() - MAX_PROVEN_FINGERPRINTS);
        }
        proofs
    }

    pub fn store(&self, entry_dir: &Path) -> std::io::Result<()> {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = entry_dir.join(format!("{META_FILE}.tmp.{}.{seq}", std::process::id()));

        let bytes = serde_json::to_vec_pretty(self)?;
        {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }

        std::fs::rename(&tmp, entry_dir.join(META_FILE)).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        // nosemgrep: rust.lang.security.temp-dir.temp-dir -- test fixture; names carry pid/thread/counter and hold no secrets
        let dir = std::env::temp_dir().join(format!(
            "git-cli-proxy-meta-{tag}-{}-{}",
            std::process::id(),
            now_epoch_s()
        ));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            panic!("create temp dir: {e}");
        }
        dir
    }

    fn sample() -> RepoMeta {
        RepoMeta {
            incarnation: "inc0".to_owned(),
            clone_url: "https://example.com/a.git".to_owned(),
            tenant_id: "t".to_owned(),
            source_id: "s".to_owned(),
            last_fetched_at_epoch_s: 100,
            last_accessed_at_epoch_s: 200,
            size_bytes: 42,
            skeleton_bytes: 40,
            generation: 3,
            cred_fingerprints: vec!["deadbeef".to_owned()],
            full_clone: false,
            skeleton_packs: Some(vec!["pack-0000".to_owned()]),
        }
    }

    #[test]
    fn an_unknown_skeleton_reads_and_writes_as_an_empty_list() {
        let dir = temp_dir("skeleton");
        let document = |packs: &str| {
            format!(
                r#"{{"clone_url":"https://example.com/a.git","tenant_id":"t","source_id":"s",
                "last_fetched_at_epoch_s":1,"last_accessed_at_epoch_s":1,"size_bytes":1,
                "skeleton_bytes":1,"generation":1{packs}}}"#
            )
        };
        let cases = [
            ("absent", document(""), None),
            ("empty", document(r#","skeleton_packs":[]"#), None),
            (
                "recorded",
                document(r#","skeleton_packs":["pack-1"]"#),
                Some(vec!["pack-1".to_owned()]),
            ),
        ];
        for (name, json, expected) in cases {
            if let Err(e) = std::fs::write(dir.join(META_FILE), json) {
                panic!("write: {e}");
            }
            let Some(meta) = RepoMeta::load(&dir) else {
                panic!("case {name}: the document must load")
            };
            assert_eq!(meta.skeleton_packs, expected, "case {name}");
        }

        let unknown = RepoMeta {
            skeleton_packs: None,
            ..sample()
        };
        let written = serde_json::to_value(&unknown).unwrap_or_default();
        assert_eq!(
            written["skeleton_packs"],
            serde_json::json!([]),
            "an older reader must see an empty list, not null"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pre_set_document_with_one_fingerprint_still_proves_access() {
        let dir = temp_dir("legacy-fingerprint");
        let legacy = r#"{
            "clone_url": "https://example.com/a.git",
            "tenant_id": "t",
            "source_id": "s",
            "last_fetched_at_epoch_s": 100,
            "last_accessed_at_epoch_s": 200,
            "size_bytes": 42,
            "skeleton_bytes": 40,
            "generation": 3,
            "incarnation": "inc0",
            "cred_fingerprint": "deadbeef"
        }"#;
        if let Err(e) = std::fs::write(dir.join("meta.json"), legacy) {
            panic!("write legacy meta: {e}");
        }
        let Some(meta) = RepoMeta::load(&dir) else {
            panic!("a legacy document must load")
        };
        assert!(meta.proven("deadbeef"), "the old single proof must count");
        assert!(!meta.proven("other"), "and only that one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proofs_accumulate_and_the_oldest_falls_off() {
        let mut meta = sample();
        for n in 0..12 {
            meta.cred_fingerprints = RepoMeta::proofs_with(Some(&meta), format!("fp{n}"));
        }
        assert!(!meta.proven("deadbeef"), "the oldest proof must fall off");
        assert!(meta.proven("fp11"), "the newest must be present");
        assert!(meta.proven("fp4"), "the bound keeps the last eight");
        assert!(!meta.proven("fp3"), "and nothing before them");

        let repeated = RepoMeta::proofs_with(Some(&meta), "fp11".to_owned());
        assert_eq!(
            repeated.iter().filter(|p| *p == "fp11").count(),
            1,
            "re-proving must not duplicate"
        );
    }

    #[test]
    fn store_then_load_roundtrips() {
        let dir = temp_dir("roundtrip");
        if let Err(e) = sample().store(&dir) {
            panic!("store: {e}");
        }
        assert_eq!(RepoMeta::load(&dir), Some(sample()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_and_corrupt_files_load_as_none() {
        let dir = temp_dir("corrupt");
        assert_eq!(RepoMeta::load(&dir), None, "missing file");
        if let Err(e) = std::fs::write(dir.join("meta.json"), b"{not json") {
            panic!("write: {e}");
        }
        assert_eq!(RepoMeta::load(&dir), None, "corrupt file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_stores_never_publish_a_mixed_document() {
        let dir = temp_dir("concurrent");
        let writers = 32;

        std::thread::scope(|scope| {
            for generation in 0..writers {
                let dir = &dir;
                scope.spawn(move || {
                    let meta = RepoMeta {
                        generation,
                        ..sample()
                    };
                    if let Err(e) = meta.store(dir) {
                        panic!("store: {e}");
                    }
                });
            }
        });

        let Some(published) = RepoMeta::load(&dir) else {
            panic!("a spliced document was renamed into place")
        };
        assert!(
            published.generation < writers,
            "generation must be one writer's own value"
        );
        assert_eq!(
            published,
            RepoMeta {
                incarnation: "inc0".to_owned(),
                generation: published.generation,
                ..sample()
            },
            "the published document must be exactly one writer's, never a splice"
        );

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn now_epoch_s_is_recent() {
        assert!(now_epoch_s() > 1_700_000_000, "clock must be past 2023");
    }
}
