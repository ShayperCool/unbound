//! Hub planning uses the engine's regular resolver. During preview, package manifests can come
//! from the package catalog or registry metadata instead of an unpacked package. During launch,
//! each original Unity dependency is checked *before* consulting the package store or network.
use super::*;
use std::{cell::RefCell, process::Command, sync::OnceLock};

const GRANTS: &str = "UNBOUND_HUB_PACKAGE_GRANTS";
const TERMS: &str = "Unity package licenses and terms / 1";

/// A catalog entry, after the Hub has checked its engine requirement.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub pinned: bool,
    pub name: String,
    pub version: String,
    pub compat: UnboundCompat,
    pub dependencies: BTreeMap<String, String>,
    /// The package's eventual content-addressed directory, under a dedicated store.
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Notice {
    pub name: String,
    pub version: String,
    pub source: String,
    pub reason: String,
    pub license: String,
    pub license_url: String,
    pub size: Option<u64>,
    license_files: blake3::Hash,
}

/// All grants are ephemeral and bound to a canonical project path. Project files can select
/// dependencies but cannot grant approval. A Hub launch ignores project and inherited overrides.
#[derive(Debug, Clone)]
pub struct Preview {
    pub unity: Vec<Notice>,
    pub selected: BTreeSet<PathBuf>,
    pub unavailable: Vec<(String, String)>,
    pub package_version_upgrades: Vec<PackageVersionUpgrade>,
    pub fingerprint: String,
    provider: PackageProvider,
    grants: BTreeSet<String>,
}

impl Preview {
    pub fn apply(&self, command: &mut Command, approved: Option<&str>) -> Result<()> {
        anyhow::ensure!(
            self.unavailable.is_empty(),
            "Some Unbound packages are unavailable"
        );
        if !self.unity.is_empty() {
            anyhow::ensure!(
                self.provider != PackageProvider::Unbound,
                "Some Unbound replacements are unavailable"
            );
            anyhow::ensure!(
                approved == Some(&self.fingerprint),
                "Review the Unity package licenses before continuing"
            );
        }
        command
            .env(ENV_PACKAGE_PROVIDER, self.provider.as_str())
            .env_remove(ENV_PACKAGE_OVERRIDES)
            .env(ENV_UNBOUND_PACKAGES, std::env::join_paths(&self.selected)?)
            .env(
                GRANTS,
                self.grants.iter().cloned().collect::<Vec<_>>().join(","),
            );
        Ok(())
    }
}

struct Launch {
    policy: PackagePolicy,
    grants: BTreeSet<String>,
}
static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// Consume the one-launch policy before initializing the runtime or starting its children.
/// Launching a second editor must never confer the first project's permissions.
///
/// # Safety
/// The caller must be single-threaded, before other threads can read the environment.
pub unsafe fn attach() -> Result<()> {
    if std::env::var_os(GRANTS).is_none() {
        return Ok(());
    }
    let raw = std::env::var(GRANTS)?;
    let grants = raw
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let provider = PackageProvider::parse(&std::env::var(ENV_PACKAGE_PROVIDER)?)?;
    let dirs = std::env::var_os(ENV_UNBOUND_PACKAGES).context("Hub package directories missing")?;
    let policy = PackagePolicy {
        provider,
        overrides: BTreeMap::new(),
        unbound_package_dirs: std::env::split_paths(&dirs)
            .filter(|p| !p.as_os_str().is_empty())
            .collect(),
    };
    LAUNCH
        .set(Launch { policy, grants })
        .map_err(|_| anyhow::anyhow!("Hub package policy already attached"))?;
    // SAFETY: the caller guarantees exclusive access to the environment during startup.
    unsafe {
        std::env::remove_var(GRANTS);
        std::env::remove_var(ENV_PACKAGE_PROVIDER);
        std::env::remove_var(ENV_UNBOUND_PACKAGES);
    }
    Ok(())
}

pub(super) fn grants() -> Option<&'static BTreeSet<String>> {
    LAUNCH.get().map(|launch| &launch.grants)
}

pub(super) fn policy() -> Option<PackagePolicy> {
    LAUNCH.get().map(|launch| launch.policy.clone())
}

/// The function only consults package metadata. Nothing in the project is written or compiled.
pub fn preview(
    project: &Path,
    install: &UnityInstall,
    rules: PackageResolutionRules,
    policy: &PackagePolicy,
    candidates: &[Candidate],
    check: &dyn Fn(&str) -> Result<()>,
) -> Result<Preview> {
    let project = crate::canonical(project)?;
    let offline = std::env::var_os("UNBOUND_OFFLINE").is_some();
    let plan = Planning {
        candidates,
        check,
        offline,
        metadata: RefCell::default(),
        notices: RefCell::default(),
    };
    let resolution = resolve_inner(&project, install, rules, policy, Some(&plan), None, offline)?;
    let allowed = plan.notices.into_inner();
    let grants: BTreeSet<_> = allowed.keys().cloned().collect();
    let mut unity: Vec<Notice> = allowed.into_values().collect();
    unity.extend(
        resolution
            .unreplaced_unity
            .into_iter()
            .filter(|missing| {
                missing.explicit_override || !is_pure_editor_tooling_unity_package(&missing.name)
            })
            .map(|missing| Notice {
                name: missing.name,
                version: missing.requested_version,
                reason: missing.reason,
                source: "Unity".into(),
                license: String::new(),
                license_url: String::new(),
                size: None,
                license_files: blake3::hash(&[]),
            }),
    );
    unity.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let mut fingerprint = blake3::Hasher::new();
    fingerprint.update(TERMS.as_bytes());
    fingerprint.update(policy.provider.as_str().as_bytes());
    for notice in &unity {
        fingerprint.update(notice.license.as_bytes());
        fingerprint.update(&[0]);
        fingerprint.update(notice.license_url.as_bytes());
        fingerprint.update(notice.license_files.as_bytes());
    }
    for token in &grants {
        fingerprint.update(token.as_bytes());
    }
    let mut unavailable = Vec::new();
    for (name, version, source) in resolution.missing {
        if name.starts_with("com.unbound.") && source == "registry" {
            unavailable.push((name, version));
        } else {
            anyhow::bail!("Could not locate {name}@{version} ({source})");
        }
    }
    Ok(Preview {
        unity,
        unavailable,
        package_version_upgrades: resolution.package_version_upgrades,
        selected: resolution
            .packages
            .into_iter()
            .filter(|p| p.source == PackageSource::Unbound)
            .map(|p| p.root)
            .collect(),
        fingerprint: fingerprint.finalize().to_hex().to_string(),
        provider: policy.provider,
        grants,
    })
}

pub(super) struct Planning<'a> {
    candidates: &'a [Candidate],
    check: &'a dyn Fn(&str) -> Result<()>,
    offline: bool,
    metadata: RefCell<HashMap<PathBuf, BTreeMap<String, String>>>,
    pub(super) notices: RefCell<BTreeMap<String, Notice>>,
}

impl Planning<'_> {
    pub(super) fn add_catalog(&self, index: &mut UnboundPackageIndex) {
        for candidate in self.candidates {
            let compat = &candidate.compat;
            // Local developer stores take precedence over an otherwise identical catalog entry.
            let pkg = IndexedUnboundPackage {
                pinned: candidate.pinned,
                dir_idx: usize::MAX,
                name: candidate.name.clone(),
                version: candidate.version.clone(),
                pkg_ver: semver::Version::parse(&candidate.version),
                root: candidate.root.clone(),
                compat: Some(compat.clone()),
                compat_version: compat.compat_version.clone(),
                compat_ver: semver::Version::parse(&compat.compat_version),
            };
            self.metadata
                .borrow_mut()
                .insert(pkg.root.clone(), candidate.dependencies.clone());
            index
                .by_name
                .entry(pkg.name.clone())
                .or_default()
                .push(pkg.clone());
            index
                .by_replaces
                .entry(compat.replaces.clone())
                .or_default()
                .push(pkg);
        }
    }

    pub(super) fn dependencies(&self, root: &Path) -> Option<BTreeMap<String, String>> {
        self.metadata.borrow().get(root).cloned()
    }

    /// Return a real package root for a local/cached manifest, or a virtual one for metadata
    /// read without fetching a package archive. A lock already lists transitive dependencies.
    pub(super) fn inspect(
        &self,
        request: &Request<'_>,
        expand: bool,
        reason: Option<&str>,
    ) -> Result<(PathBuf, PackageSource, String)> {
        let Request {
            name,
            version,
            source,
            root,
            registry,
            ..
        } = *request;
        (self.check)(name)?;
        let kind = match source {
            "embedded" => PackageSource::Embedded,
            "local" => PackageSource::Local,
            "local-tarball" => PackageSource::LocalTarball,
            "builtin" => PackageSource::BuiltIn,
            "git" => PackageSource::Git,
            _ => PackageSource::Registry,
        };
        let original = is_replaceable_unity_package(name);
        let key = if original {
            request.token()?
        } else {
            format!("{name}@{version}")
        };
        let path = root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(format!(".preview-{key}")));
        let json = if let Some(root) = root {
            if root.is_dir() {
                serde_json::from_slice(&read_package_bytes(root)?)?
            } else {
                tar_manifest(root)?
            }
        } else if kind == PackageSource::Registry && expand {
            anyhow::ensure!(
                !self.offline,
                "Offline and missing metadata for {name}@{version}"
            );
            let doc = registry_document(registry, name, crate::upm_config::user())?
                .with_context(|| format!("No registry metadata for {name} at {registry}"))?;
            let record = &doc["versions"][version];
            anyhow::ensure!(
                record.is_object(),
                "No registry metadata for {name}@{version} at {registry}"
            );
            record.clone()
        } else {
            anyhow::ensure!(
                !expand || kind == PackageSource::Git,
                "Cannot read the manifest of {name}@{version} ({source})"
            );
            serde_json::Value::Null
        };
        let actual = json["version"].as_str().unwrap_or(version);
        if kind == PackageSource::Registry {
            anyhow::ensure!(
                actual == version,
                "Expected {name}@{version}, found {actual}"
            );
        }
        if let Some(found) = json["name"].as_str() {
            anyhow::ensure!(found == name, "Expected {name}, found {found}");
        }
        if let Some(deps) = json.get("dependencies") {
            self.metadata
                .borrow_mut()
                .insert(path.clone(), serde_json::from_value(deps.clone())?);
        }
        if original {
            let license = json["license"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("See package license")
                .to_owned();
            let line = major_minor_of(actual);
            let license_url = if line.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
                format!("https://docs.unity3d.com/Packages/{name}@{line}/license/LICENSE.html")
            } else {
                "https://unity.com/legal".to_owned()
            };
            let shown_version = if kind == PackageSource::Git {
                request.revision.unwrap_or("Git revision").to_owned()
            } else {
                actual.into()
            };
            let source = match kind {
                PackageSource::Registry => registry.to_owned(),
                PackageSource::BuiltIn => "Unity installation".into(),
                PackageSource::Git => crate::git_packages::redacted(version),
                _ => path.display().to_string(),
            };
            self.notices.borrow_mut().insert(
                key,
                Notice {
                    name: name.into(),
                    version: shown_version,
                    license_files: license_files(&path)?,
                    reason: reason.unwrap_or("Unity selected").into(),
                    source,
                    license,
                    license_url,
                    size: json["dist"]["size"].as_u64(),
                },
            );
        }
        Ok((path, kind, actual.to_owned()))
    }
}

fn license_files(root: &Path) -> Result<blake3::Hash> {
    let mut hash = blake3::Hasher::new();
    for name in ["LICENSE.md", "LICENSE", "LICENSE.txt"] {
        let path = root.join(name);
        if let Ok(meta) = path.symlink_metadata()
            && meta.is_file()
        {
            hash.update(name.as_bytes());
            hash.update(&meta.len().to_le_bytes());
            hash.update_reader(std::fs::File::open(path)?)?;
        }
    }
    Ok(hash.finalize())
}

/// Identity of the request the resolver is about to satisfy, before a download or cache lookup
/// can attach any code to the project.
pub(super) struct Request<'a> {
    pub project: &'a Path,
    pub name: &'a str,
    pub version: &'a str,
    pub source: &'a str,
    pub registry: &'a str,
    pub revision: Option<&'a str>,
    pub root: Option<&'a Path>,
}

impl Request<'_> {
    fn token(&self) -> Result<String> {
        let mut hash = blake3::Hasher::new();
        hash.update(self.project.as_os_str().as_encoded_bytes());
        for s in [
            self.name,
            self.version,
            self.source,
            self.registry,
            self.revision.unwrap_or(""),
        ] {
            hash.update(&[0]);
            hash.update(s.as_bytes());
        }
        if let Some(root) = self.root
            && self.source != "registry"
        {
            hash.update(root.as_os_str().as_encoded_bytes());
            if root.is_dir() {
                hash.update(&read_package_bytes(root)?);
                hash.update(license_files(root)?.as_bytes());
            } else {
                hash.update(&std::fs::read(root)?);
            }
        }
        Ok(hash.finalize().to_hex().to_string())
    }

    pub(super) fn authorize(&self, grants: &BTreeSet<String>) -> Result<()> {
        anyhow::ensure!(
            grants.contains(&self.token()?),
            "Unity package {}@{} was not approved. Reopen the project in Hub to review the changed dependencies.",
            self.name,
            crate::git_packages::redacted(self.version)
        );
        Ok(())
    }
}

fn tar_manifest(archive: &Path) -> Result<serde_json::Value> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(archive)?));
    for entry in tar.entries()? {
        let entry = entry?;
        if entry.path()? == Path::new("package/package.json") {
            return Ok(serde_json::from_reader(entry)?);
        }
    }
    anyhow::bail!("No package manifest in {}", archive.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Sandbox {
        root: PathBuf,
        install: UnityInstall,
        rules: PackageResolutionRules,
    }

    impl Sandbox {
        fn new(id: &str) -> Self {
            let root = std::env::temp_dir().join(format!("hub-plan-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("Packages")).unwrap();
            let version = UnityVersion::new(6000, 0, 71);
            Self {
                install: UnityInstall {
                    data: root.join("Data"),
                    version,
                },
                root: crate::canonical(&root).unwrap(),
                rules: PackageResolutionRules::for_version(version),
            }
        }
        fn write(&self, path: &str, data: &str) {
            let path = self.root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        fn plan(&self, provider: PackageProvider, catalog: &[Candidate]) -> Result<Preview> {
            preview(
                &self.root,
                &self.install,
                self.rules,
                &PackagePolicy {
                    provider,
                    ..Default::default()
                },
                catalog,
                &|_| Ok(()),
            )
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn proposed_downloads_follow_their_own_graph_and_respect_compatible_pins() {
        let sandbox = Sandbox::new("catalog");
        sandbox.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.example":"1.0.0"}}"#,
        );
        sandbox.write(
            "Packages/packages-lock.json",
            r#"{"dependencies":{"com.unity.example":{"version":"1.0.0","source":"registry"}}}"#,
        );
        let pinned = Candidate {
            pinned:true,
            root: sandbox.root.join("pin"), name:"com.unbound.example".into(),version:"1.0.0".into(),
            compat: serde_json::from_str(r#"{"schemaVersion":1,"replaces":"com.unity.example","compatVersion":"1.0.0","supportedVersions":"^1.0.0"}"#).unwrap(),
            dependencies:BTreeMap::from([("com.unity.other".into(),"2.1.0".into())]),
        };
        let newer = Candidate {
            pinned: false,
            version: "1.1.0".into(),
            root: sandbox.root.join("newer"),
            dependencies: BTreeMap::new(),
            ..pinned.clone()
        };
        let plan = sandbox
            .plan(PackageProvider::Unbound, &[newer, pinned.clone()])
            .unwrap();
        assert_eq!(plan.unity.len(), 1);
        assert_eq!(plan.unity[0].name, "com.unity.other");
        assert!(plan.selected.contains(&pinned.root));
        assert!(!pinned.root.exists());
        assert!(
            plan.apply(&mut Command::new("unused"), Some(&plan.fingerprint))
                .is_err()
        );
        assert!(!sandbox.root.join("Library").exists());
    }

    #[test]
    fn consent_is_required_even_in_cache_and_scoped_to_mode_project_and_exact_dependencies() {
        let a = Sandbox::new("grant-a");
        let b = Sandbox::new("grant-b");
        for sandbox in [&a, &b] {
            sandbox.write(
                "Packages/manifest.json",
                r#"{"dependencies":{"com.unity.example":"1.0.0"}}"#,
            );
            sandbox.write("Library/PackageCache/com.unity.example@1.0.0/package.json",r#"{"name":"com.unity.example","version":"1.0.0","license":"Example","dependencies":{"com.unity.other":"2.1.0"}}"#);
            sandbox.write(
                "Library/PackageCache/com.unity.other@2.1.0/package.json",
                r#"{"name":"com.unity.other","version":"2.1.0"}"#,
            );
        }
        let plan = a.plan(PackageProvider::Hybrid, &[]).unwrap();
        assert_eq!(plan.unity.len(), 2);
        assert_eq!(plan.unity[0].license, "Example");
        assert_ne!(
            plan.fingerprint,
            b.plan(PackageProvider::Hybrid, &[]).unwrap().fingerprint
        );
        assert_ne!(
            plan.fingerprint,
            a.plan(PackageProvider::Unity, &[]).unwrap().fingerprint
        );
        let mut cmd = Command::new("unused");
        assert!(plan.apply(&mut cmd, None).is_err());
        assert!(plan.apply(&mut cmd, Some("old")).is_err());
        plan.apply(&mut cmd, Some(&plan.fingerprint)).unwrap();
        let policy = PackagePolicy {
            provider: PackageProvider::Hybrid,
            ..Default::default()
        };
        let launch = |grants: &BTreeSet<String>| {
            resolve_inner(
                &a.root,
                &a.install,
                a.rules,
                &policy,
                None,
                Some(grants),
                true,
            )
        };
        assert!(
            launch(&BTreeSet::new())
                .unwrap_err()
                .to_string()
                .contains("not approved")
        );
        assert_eq!(launch(&plan.grants).unwrap().packages.len(), 2);
        a.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.example":"1.0.1"}}"#,
        );
        assert!(
            launch(&plan.grants)
                .unwrap_err()
                .to_string()
                .contains("1.0.1")
        );
    }

    #[test]
    fn embedded_license_changes_revoke_consent_and_modules_are_exempt() {
        let s = Sandbox::new("embedded");
        s.write("Packages/manifest.json", r#"{"dependencies":{}}"#);
        s.write(
            "Packages/Example/package.json",
            r#"{"name":"com.unity.example","version":"1.0.0"}"#,
        );
        s.write(
            "Packages/Module/package.json",
            r#"{"name":"com.unity.modules.audio","version":"1.0.0"}"#,
        );
        let previous = s.plan(PackageProvider::Unity, &[]).unwrap();
        assert_eq!(previous.unity.len(), 1);
        s.write("Packages/Example/LICENSE.md", "updated terms");
        let changed = s.plan(PackageProvider::Unity, &[]).unwrap();
        assert_ne!(previous.fingerprint, changed.fingerprint);
        assert!(
            resolve_inner(
                &s.root,
                &s.install,
                s.rules,
                &PackagePolicy::default(),
                None,
                Some(&previous.grants),
                true,
            )
            .is_err()
        );
    }

    #[test]
    fn scoped_unity_mirror_is_rejected_before_any_download() {
        let s = Sandbox::new("scoped");
        s.write("Packages/manifest.json", r#"{"dependencies":{"com.unity.example":"1.0.0"},"scopedRegistries":[{"scopes":["com.unity"],"url":"https://unsupported.invalid"}]}"#);
        assert!(
            s.plan(PackageProvider::Unity, &[])
                .unwrap_err()
                .to_string()
                .contains("directly")
        );
    }
    #[test]
    fn package_notices_hide_git_credentials_and_identify_locked_revision() {
        let s = Sandbox::new("git");
        s.write("Packages/manifest.json", r#"{"dependencies":{}}"#);
        s.write("Packages/packages-lock.json",r#"{"dependencies":{"com.unity.example":{"version":"https://user:private@host.invalid/repo.git#main","source":"git","hash":"deadbeef"}}}"#);
        for mode in [
            PackageProvider::Unbound,
            PackageProvider::Hybrid,
            PackageProvider::Unity,
        ] {
            let p = s.plan(mode, &[]).unwrap();
            assert_eq!(p.unity.len(), 1);
            assert!(!format!("{:?}", p.unity).contains("private"));
            if mode != PackageProvider::Unbound {
                assert_eq!(p.unity[0].version, "deadbeef");
            }
        }
    }

    #[test]
    fn cached_package_license_changes_invalidate_saved_choices() {
        let s = Sandbox::new("cached-license");
        s.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.example":"1.0.0"}}"#,
        );
        s.write(
            "Library/PackageCache/com.unity.example@1.0.0/package.json",
            r#"{"name":"com.unity.example","version":"1.0.0"}"#,
        );
        let before = s.plan(PackageProvider::Unity, &[]).unwrap();
        s.write(
            "Library/PackageCache/com.unity.example@1.0.0/LICENSE.md",
            "new terms",
        );
        let after = s.plan(PackageProvider::Unity, &[]).unwrap();
        assert_ne!(before.fingerprint, after.fingerprint);
    }
    fn candidate(s: &Sandbox, name: &str, version: &str, requires: Option<&str>) -> Candidate {
        let dependencies = requires
            .into_iter()
            .map(|version| ("com.unbound.shared".to_owned(), version.to_owned()))
            .collect();
        Candidate {
            pinned: false,
            name: format!("com.unbound.{name}"),
            version: version.to_owned(),
            root: s.root.join(format!("{name}-{version}")),
            compat: serde_json::from_value(serde_json::json!({
                "schemaVersion":1,"replaces":format!("com.unity.{name}"),
                "compatVersion":version,"supportedVersions":"*"
            }))
            .unwrap(),
            dependencies,
        }
    }

    fn graph(s: &Sandbox, locked: bool) {
        s.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.a":"1.0.0","com.unity.b":"1.0.0"}}"#,
        );
        if locked {
            s.write(
                "Packages/packages-lock.json",
                r#"{"dependencies":{
                "com.unity.a":{"version":"1.0.0","source":"registry"},
                "com.unity.b":{"version":"1.0.0","source":"registry"}
            }}"#,
            );
        }
    }

    #[test]
    fn conflicting_replacement_ranges_report_both_requesters_with_and_without_a_lock() {
        for locked in [true, false] {
            let s = Sandbox::new("conflicting");
            graph(&s, locked);
            let catalog = [
                candidate(&s, "a", "1.0.0", Some(">=1.0.0 <2.0.0")),
                candidate(&s, "b", "1.0.0", Some(">=2.0.0 <3.0.0")),
                candidate(&s, "shared", "1.1.0", None),
                candidate(&s, "shared", "2.0.0", None),
            ];
            let error = s
                .plan(PackageProvider::Unbound, &catalog)
                .unwrap_err()
                .to_string();
            for expected in [
                "com.unbound.a@1.0.0",
                "com.unbound.b@1.0.0",
                "com.unbound.shared",
                ">=1.0.0 <2.0.0",
                ">=2.0.0 <3.0.0",
            ] {
                assert!(error.contains(expected), "{error}");
            }
        }
    }

    #[test]
    fn overlapping_replacement_ranges_choose_the_common_version_with_and_without_a_lock() {
        for locked in [true, false] {
            let s = Sandbox::new("overlap");
            graph(&s, locked);
            let mut catalog = [
                candidate(&s, "a", "1.0.0", Some(">=1.0.0 <2.0.0")),
                candidate(&s, "b", "1.0.0", Some(">=1.1.0 <3.0.0")),
                candidate(&s, "shared", "1.1.0", None),
                candidate(&s, "shared", "2.0.0", None),
            ];
            catalog[3]
                .dependencies
                .insert("com.unity.old".into(), "1.0.0".into());
            s.write(
                "Library/PackageCache/com.unity.old@1.0.0/package.json",
                r#"{"name":"com.unity.old","version":"1.0.0"}"#,
            );
            let plan = s.plan(PackageProvider::Hybrid, &catalog).unwrap();
            assert!(
                plan.unity.is_empty(),
                "A superseded version cannot require consent"
            );
            assert!(plan.selected.contains(&catalog[2].root));
            assert!(!plan.selected.contains(&catalog[3].root));
            assert!(plan.unavailable.is_empty());
        }
    }

    #[test]
    fn compatible_transitive_pin_precedes_an_exact_version_released_later() {
        let s = Sandbox::new("pin");
        s.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.a":"1.0.0"}}"#,
        );
        let mut catalog = [
            candidate(&s, "a", "1.0.0", Some("1.0.0")),
            candidate(&s, "shared", "1.1.0", None),
            candidate(&s, "shared", "1.0.0", None),
        ];
        let initial = s.plan(PackageProvider::Unbound, &catalog[..2]).unwrap();
        assert!(initial.selected.contains(&catalog[1].root));
        let fresh = s.plan(PackageProvider::Unbound, &catalog).unwrap();
        assert!(fresh.selected.contains(&catalog[2].root));
        catalog[1].pinned = true;
        let pinned = s.plan(PackageProvider::Unbound, &catalog).unwrap();
        assert_eq!(initial.selected, pinned.selected);
    }

    #[test]
    fn hub_preview_and_grants_match_on_cross_release_builtin_fallbacks() {
        let s = Sandbox::new("cross-release-builtin");
        let builtin = s.install.builtin_packages_dir();
        fs::create_dir_all(builtin.join("com.unity.major-shift")).unwrap();
        fs::write(
            builtin.join("com.unity.major-shift/package.json"),
            r#"{"name":"com.unity.major-shift","version":"17.0.4","dependencies":{"com.unity.major-shift.dep":"1.0.0"}}"#,
        )
        .unwrap();
        fs::create_dir_all(builtin.join("com.unity.major-shift.dep")).unwrap();
        fs::write(
            builtin.join("com.unity.major-shift.dep/package.json"),
            r#"{"name":"com.unity.major-shift.dep","version":"1.0.0"}"#,
        )
        .unwrap();
        s.write(
            "Library/PackageCache/com.unity.collections@2.4.2/package.json",
            r#"{"name":"com.unity.collections","version":"2.4.2"}"#,
        );
        s.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.collections":"2.4.2","com.unity.major-shift":"18.0.0"}}"#,
        );
        s.write(
            "Packages/packages-lock.json",
            r#"{"dependencies":{"com.unity.collections":{"version":"6.4.0","source":"builtin"},"com.unity.major-shift":{"version":"18.0.0","source":"builtin"}}}"#,
        );

        let plan = s.plan(PackageProvider::Unity, &[]).unwrap();
        let notice_names: BTreeSet<&str> = plan.unity.iter().map(|n| n.name.as_str()).collect();
        assert!(notice_names.contains("com.unity.collections"));
        assert!(notice_names.contains("com.unity.major-shift"));
        assert!(
            notice_names.contains("com.unity.major-shift.dep"),
            "cross-major built-in fallback must include transitive built-in deps in Hub preview: {notice_names:?}"
        );

        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            ..Default::default()
        };
        let launched = resolve_inner(
            &s.root,
            &s.install,
            s.rules,
            &policy,
            None,
            Some(&plan.grants),
            true,
        )
        .expect("grants from Hub preview must authorize cross-release built-in fallbacks");
        assert!(
            launched
                .packages
                .iter()
                .any(|p| p.name == "com.unity.collections" && p.version == "2.4.2")
        );
        assert!(
            launched
                .packages
                .iter()
                .any(|p| p.name == "com.unity.major-shift" && p.version == "17.0.4")
        );
        assert!(
            launched
                .packages
                .iter()
                .any(|p| p.name == "com.unity.major-shift.dep" && p.version == "1.0.0")
        );
    }

    #[test]
    fn hub_preview_skips_pure_editor_tooling_in_unbound_mode_but_blocks_runtime_and_overrides() {
        let s = Sandbox::new("pure-tooling-hub");
        s.write(
            "Packages/manifest.json",
            r#"{"dependencies":{"com.unity.ide.rider":"3.0.39","com.unity.collab-proxy":"2.12.4","com.unity.multiplayer.center":"1.0.1"}}"#,
        );
        s.write(
            "Packages/packages-lock.json",
            r#"{"dependencies":{"com.unity.ide.rider":{"version":"3.0.39","source":"registry"},"com.unity.collab-proxy":{"version":"2.12.4","source":"registry"},"com.unity.multiplayer.center":{"version":"1.0.1","source":"builtin"}}}"#,
        );

        let plan = s.plan(PackageProvider::Unbound, &[]).unwrap();
        assert!(
            plan.unity.is_empty(),
            "pure IDE/editor-tooling packages must not block Hub Unbound mode: {:?}",
            plan.unity
        );
        plan.apply(&mut Command::new("unused"), None)
            .expect("Unbound mode should launch without consent when only pure tooling is skipped");

        // Control 1: explicit override on a pure IDE package must still block Hub Unbound mode.
        let mut override_policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            ..Default::default()
        };
        override_policy
            .overrides
            .insert("com.unity.ide.rider".into(), PackageProvider::Unbound);
        let override_plan = preview(&s.root, &s.install, s.rules, &override_policy, &[], &|_| {
            Ok(())
        })
        .unwrap();
        assert_eq!(override_plan.unity.len(), 1);
        assert_eq!(override_plan.unity[0].name, "com.unity.ide.rider");
        assert!(
            override_plan
                .apply(
                    &mut Command::new("unused"),
                    Some(&override_plan.fingerprint)
                )
                .is_err()
        );

        // Control 2: runtime Unity package (`com.unity.visualscripting`) must still block.
        s.write(
            "Packages/packages-lock.json",
            r#"{"dependencies":{"com.unity.ide.rider":{"version":"3.0.39","source":"registry"},"com.unity.visualscripting":{"version":"1.9.11","source":"registry"}}}"#,
        );
        let runtime_plan = s.plan(PackageProvider::Unbound, &[]).unwrap();
        assert_eq!(runtime_plan.unity.len(), 1);
        assert_eq!(runtime_plan.unity[0].name, "com.unity.visualscripting");
        assert!(
            runtime_plan
                .apply(&mut Command::new("unused"), Some(&runtime_plan.fingerprint))
                .is_err()
        );
    }
}
