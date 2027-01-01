//! Include dependencies of the live variants in one renderer or declaration provider.
//! The index is shared by its worker compilers, never by unrelated projects or offline builds.

use crate::precache::{Deps, FileHashCache};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

#[derive(Default, Clone)]
pub struct LiveIncludes(Arc<Shared>);

#[derive(Default)]
struct Shared {
    // A watcher event must not slip between a worker reading an include (or validating a
    // disk hit) and publishing its edges. Workers read concurrently. Never join under this lock.
    recording: RwLock<()>,
    index: Mutex<Index>,
}

#[derive(Default)]
struct Index {
    by_include: HashMap<PathBuf, Include>,
    programs: HashMap<PathBuf, HashSet<[u8; 16]>>,
    hashes: FileHashCache,
    watched_roots: Vec<PathBuf>,
    outside_roots: HashSet<PathBuf>,
}

struct Include {
    // None records a missing file, including higher-priority candidates ahead of a fallback.
    hash: Option<String>,
    // Two variants may have read different revisions before the next refresh.
    mixed: bool,
    consumers: HashSet<PathBuf>,
}

impl LiveIncludes {
    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.0
            .index
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn recording(&self) -> std::sync::RwLockReadGuard<'_, ()> {
        self.0
            .recording
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn program(&self, file: &Path, hash: [u8; 16]) {
        self.index()
            .programs
            .entry(file.to_owned())
            .or_default()
            .insert(hash);
    }

    /// Replay validated dependencies even when a disk hit skips preprocessing entirely.
    pub fn record(&self, file: &Path, deps: &Deps) {
        self.record_paths(
            file,
            deps.files
                .iter()
                .map(|d| (d.path.as_path(), Some(d.hash.as_str())))
                .chain(deps.absent.iter().map(|p| (p.as_path(), None))),
        );
    }

    pub(crate) fn record_paths<'a>(
        &self,
        file: &Path,
        paths: impl Iterator<Item = (&'a Path, Option<&'a str>)>,
    ) {
        let mut index = self.index();
        for (path, hash) in paths {
            let include = match index.by_include.get_mut(path) {
                Some(known) => {
                    known.mixed |= known.hash.as_deref() != hash;
                    known
                }
                None => {
                    if !index.watched_roots.is_empty()
                        && !index
                            .watched_roots
                            .iter()
                            .any(|root| path.starts_with(root))
                    {
                        index.outside_roots.insert(path.to_owned());
                    }
                    index
                        .by_include
                        .entry(path.to_owned())
                        .or_insert_with(|| Include {
                            hash: hash.map(str::to_owned),
                            mixed: false,
                            consumers: HashSet::new(),
                        })
                }
            };
            if !include.consumers.contains(file) {
                include.consumers.insert(file.to_owned());
            }
        }
    }

    /// Watcher events cover only the mutable project roots. Also check recorded candidates
    /// outside them (including missing files that could shadow a fallback). An explicit import
    /// supplies just its paths and no watcher roots. A full refresh supplies no dirty set.
    pub fn changed_consumers(
        &self,
        dirty: Option<&HashSet<PathBuf>>,
        roots: &[PathBuf],
    ) -> HashSet<PathBuf> {
        let _exclusive = self
            .0
            .recording
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut changed = HashSet::new();
        let mut index = self.index();
        let Index {
            by_include,
            hashes,
            watched_roots,
            outside_roots,
            ..
        } = &mut *index;
        let mut check = |path: &Path, entry: &Include, event: bool| {
            if event {
                hashes.forget(path);
            }
            if entry.mixed || hashes.hash_file(path) != entry.hash {
                changed.extend(entry.consumers.iter().cloned());
            }
        };
        if let Some(paths) = dirty {
            for path in paths {
                if let Some(entry) = by_include.get(path) {
                    check(path, entry, true);
                }
            }
            if !roots.is_empty() {
                if watched_roots != roots {
                    *watched_roots = roots.to_vec();
                    *outside_roots = by_include
                        .keys()
                        .filter(|path| !roots.iter().any(|root| path.starts_with(root)))
                        .cloned()
                        .collect();
                }
                for path in outside_roots.iter() {
                    check(path, &by_include[path], false);
                }
            }
        } else {
            for (path, entry) in by_include {
                check(path, entry, false);
            }
        }
        changed
    }

    /// Call after retiring old compiler workers. Drop every edge of affected consumers so
    /// variants rebuilt with different conditional includes no longer watch obsolete paths.
    pub fn forget(&self, files: &HashSet<PathBuf>) -> HashSet<[u8; 16]> {
        let mut index = self.index();
        index.by_include.retain(|_, entry| {
            entry.consumers.retain(|file| !files.contains(file));
            !entry.consumers.is_empty()
        });
        let Index {
            by_include,
            outside_roots,
            ..
        } = &mut *index;
        outside_roots.retain(|p| by_include.contains_key(p));
        index.hashes.clear();
        files
            .iter()
            .filter_map(|file| index.programs.remove(file))
            .flatten()
            .collect()
    }

    pub fn clear(&self) {
        *self.index() = Index::default();
    }
}

#[test]
fn live_dependencies_survive_disk_hits_and_failed_nested_includes() {
    use crate::{Includes, Program, Settings, ShaderCompiler};
    let project = std::env::temp_dir().join(format!(
        "unbound-include-index-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let root = project.join("Assets");
    std::fs::create_dir_all(&root).unwrap();
    let leaf = root.join("tone.custom");
    let shadow = root.join("outer.inc");
    std::fs::write(&leaf, "#define TONE 1.0\n").unwrap();
    std::fs::write(
        project.join("outer.inc"),
        "#include \"Assets/tone.custom\"\n",
    )
    .unwrap();
    let program = Program {
        file: root.join("Color.shader"),
        source: r#"#pragma vertex V
#pragma fragment F
#pragma multi_compile _ COLOR
#ifdef COLOR
#include "outer.inc"
#else
#define TONE 0.0
#endif
float4 V(float4 p : POSITION) : SV_POSITION { return p; }
float4 F() : SV_Target { return float4(TONE,0,0,1); }
"#
        .into(),
        cg: false,
        light_mode: None,
    };
    let settings = Settings {
        includes: Includes {
            project: project.clone(),
            ..Default::default()
        },
        cache_dir: Some(project.join("cache")),
        ..Default::default()
    };
    let compile = |c: &mut ShaderCompiler| c.compile(&program, &["COLOR".into()], true);
    let expected = compile(&mut ShaderCompiler::new(settings.clone()).unwrap()).unwrap();
    let index = LiveIncludes::default();
    let mut warm = ShaderCompiler::new(settings)
        .unwrap()
        .with_live_includes(index.clone());
    assert_eq!(compile(&mut warm).unwrap(), expected);
    assert_eq!(warm.preprocess_runs(), 0);
    assert!(index.changed_consumers(None, &[]).is_empty());
    let consumers = HashSet::from([program.file.clone()]);
    std::fs::remove_file(&leaf).unwrap();
    assert_eq!(index.changed_consumers(None, &[]), consumers);
    assert_eq!(
        index.forget(&consumers),
        HashSet::from([program.content_hash()])
    );
    warm.clear_caches();
    assert!(compile(&mut warm).is_err());
    std::fs::write(&leaf, "#define TONE 1.0\n").unwrap();
    assert_eq!(
        index.changed_consumers(Some(&HashSet::from([leaf.clone()])), &[]),
        consumers
    );
    index.forget(&consumers);
    warm.clear_caches();
    assert_eq!(compile(&mut warm).unwrap(), expected);
    std::fs::write(&shadow, "#define TONE 0.5\n").unwrap();
    assert_eq!(index.changed_consumers(None, &[]), consumers);
    index.forget(&consumers);
    warm.clear_caches();
    assert_ne!(compile(&mut warm).unwrap().fragment, expected.fragment);
    std::fs::remove_file(leaf).unwrap();
    assert!(
        index.changed_consumers(None, &[]).is_empty(),
        "old dependency was shadowed"
    );
    std::fs::remove_dir_all(project).unwrap();
}

#[test]
fn edit_compile_revert_invalidates_mixed_snapshots() {
    let index = LiveIncludes::default();
    let here = PathBuf::from(file!());
    let a = PathBuf::from("a.shader");
    let b = PathBuf::from("b.shader");
    // The file was absent for the first compile, briefly present for the second and
    // absent again at refresh. No comparison to just the first hash can detect this.
    let missing = here.join("nested.inc");
    index.record_paths(&a, std::iter::once((missing.as_path(), None)));
    index.record_paths(
        &b,
        std::iter::once((missing.as_path(), Some("intermediate"))),
    );
    assert_eq!(
        index.changed_consumers(Some(&HashSet::from([missing])), &[]),
        HashSet::from([a, b])
    );
}
