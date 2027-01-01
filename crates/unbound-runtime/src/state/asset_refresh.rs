use super::*;

/// Normalizes a Unity asset path (`Assets/...`, `Packages/...`) to a case-insensitive key with
/// forward slashes.
pub(super) fn normalize_unity_asset_key(path: &str) -> String {
    let mut key = path.to_ascii_lowercase();
    if key.as_bytes().contains(&b'\\') {
        key = key.replace('\\', "/");
    }
    key
}

/// Seeds the session-scoped remembered GUID table from an initial `AssetDb`.
pub(super) fn seed_remembered_guids(db: &AssetDb) -> Mutex<HashMap<String, Guid>> {
    let mut map = HashMap::with_capacity(db.len());
    for asset in db.iter() {
        map.insert(normalize_unity_asset_key(&asset.path), asset.guid);
    }
    Mutex::new(map)
}

/// The `Resources` keys of every asset of `db`.
pub(super) fn resources_of(db: &AssetDb) -> HashMap<String, Vec<Guid>> {
    let mut resources: HashMap<String, Vec<Guid>> = HashMap::new();
    for asset in db.iter() {
        if asset.is_folder {
            continue;
        }
        for key in resources_keys(&asset.path) {
            resources.entry(key).or_default().push(asset.guid);
        }
    }
    resources
}

impl RuntimeState {
    /// Selects the GUID to write into a newly created `.meta` for `asset_path`: reuses the
    /// session's remembered GUID for that path when no other live asset (nor another path in the
    /// same import/refresh batch) currently claims it, matching Unity 6000.0.71f1.
    pub(super) fn guid_for_new_meta(
        &self,
        asset_path: &str,
        db: &AssetDb,
        taken: &HashMap<Guid, String>,
        extra_claimed: &HashMap<Guid, String>,
        gone_paths: &HashSet<String>,
    ) -> Guid {
        let norm = normalize_unity_asset_key(asset_path);
        let candidate = self.remembered_guids.lock_or_recover().get(&norm).copied();
        if let Some(guid) = candidate {
            let owned_in_db = db.by_guid(guid).is_some_and(|other| {
                let other_norm = normalize_unity_asset_key(&other.path);
                other_norm != norm && !gone_paths.contains(&other_norm) && other.file.exists()
            });
            let owned_in_taken = taken.get(&guid).is_some_and(|other| other != &norm);
            let owned_on_disk = extra_claimed.get(&guid).is_some_and(|other| other != &norm);
            if !owned_in_db && !owned_in_taken && !owned_on_disk {
                return guid;
            }
        }
        unbound_assets::new_meta::new_guid()
    }

    /// Brings the database up to date for the assets at `paths` as the Editor imports them: a
    /// file or folder without a `.meta` gets one (`main` the main object's file id of a native
    /// asset an API created), one that is gone leaves the database, and one with a `.meta` is
    /// listed as its `.meta` says; a `.meta` whose GUID another asset has (a copied file) gets a
    /// new one, as the Editor gives it. Hidden names and what is inside a folder plug-in are no
    /// assets. Each path's result says what it is now (an empty GUID: not an asset) or why it
    /// was not imported; one path's failure does not stop the others.
    pub(super) fn import_paths(&self, paths: &[ImportPath]) -> Vec<serde_json::Value> {
        self.import_with_shader_changes(paths).0
    }

    pub(super) fn import_with_shader_changes(
        &self,
        paths: &[ImportPath],
    ) -> (Vec<serde_json::Value>, bool) {
        let (assets, shaders_changed) = self.import_asset_entries(paths);
        if shaders_changed {
            return (assets, true);
        }
        let dirty = paths.iter().filter_map(|p| self.file_of(&p.path)).collect();
        (assets, self.refresh_shader_includes(Some(&dirty), &[]))
    }

    fn import_asset_entries(&self, paths: &[ImportPath]) -> (Vec<serde_json::Value>, bool) {
        let mut found = Vec::with_capacity(paths.len());
        let mut entries: Vec<(String, Option<unbound_project::assetdb::Asset>)> =
            Vec::with_capacity(paths.len());
        let mut taken: HashMap<Guid, String> = HashMap::new();
        let db = self.db();
        for request in paths {
            match self.import_path(request, &db, &taken) {
                Ok(Some((asset, conflict, own_section, new_meta))) => {
                    let mut result = json!({
                        "guid": asset.guid.to_string(),
                        "kind": listed_kind(&asset),
                        "importer": asset_importer(&asset),
                        "labels": asset.labels,
                        "bundle": asset.bundle.name,
                        "variant": asset.bundle.variant,
                    });
                    if let Some((guid, owner)) = conflict {
                        result["conflict"] = json!({ "guid": guid.to_string(), "owner": owner });
                    }
                    if own_section {
                        result["ownSection"] = json!(true);
                    }
                    if new_meta {
                        result["newMeta"] = json!(true);
                    }
                    found.push(result);
                    taken.insert(asset.guid, normalize_unity_asset_key(&request.path));
                    entries.push((request.path.clone(), Some(asset)));
                }
                Ok(None) => {
                    found.push(json!({ "guid": "" }));
                    entries.push((request.path.clone(), None));
                }
                Err(e) => found.push(json!({ "guid": "", "error": format!("{e:#}") })),
            }
        }
        let resources = entries
            .iter()
            .any(|(path, _)| !resources_keys(path).is_empty());
        let prefabs = entries
            .iter()
            .any(|(path, _)| path.to_ascii_lowercase().ends_with(".prefab"));
        let shaders_changed = entries
            .iter()
            .any(|(path, _)| shader_source(path) == Some(ShaderSource::Root));
        let had_entries = !entries.is_empty();
        // Release the local read-snapshot `Arc<AssetDb>` before acquiring the write lock so
        // `Arc::make_mut` mutates in place instead of cloning the full database.
        drop(db);
        if had_entries {
            self.update_db(resources, |db| {
                let mut remembered = self.remembered_guids.lock_or_recover();
                for (path, asset) in entries {
                    db.remove_path(&path);
                    if let Some(asset) = asset {
                        remembered.insert(normalize_unity_asset_key(&asset.path), asset.guid);
                        db.insert(asset);
                    }
                }
            });
            if prefabs {
                self.loader.invalidate(None);
                crate::imported_prefabs::forget_preprocessed_prefab(None);
            }
            if shaders_changed {
                self.invalidate_shaders();
            }
            self.scene_prefetch.lock_or_recover().clear(0);
            *self.atlas_index.write_or_recover() = None;
            *self.build_atlas_index.write_or_recover() = None;
            self.loaded_atlas_blobs.write_or_recover().clear();
        }
        (found, shaders_changed)
    }

    /// One path of [`Self::import_paths`]: the asset it is now (with the GUID it had and the
    /// asset that holds it when that GUID was another's), None when nothing is there.
    #[allow(clippy::type_complexity)]
    pub(super) fn import_path(
        &self,
        request: &ImportPath,
        db: &AssetDb,
        taken: &HashMap<Guid, String>,
    ) -> Result<
        Option<(
            unbound_project::assetdb::Asset,
            Option<(Guid, String)>,
            bool,
            bool,
        )>,
    > {
        let file = self
            .file_of(&request.path)
            .with_context(|| format!("{} is no asset of the project", request.path))?;
        let mut segments = request.path.split('/').skip(1).peekable();
        while let Some(segment) = segments.next() {
            anyhow::ensure!(
                !unbound_project::assetdb::is_hidden(segment),
                "{}: a hidden name is no asset",
                request.path
            );
            anyhow::ensure!(
                segments.peek().is_none()
                    || !unbound_assets::new_meta::is_folder_plugin(Path::new(segment)),
                "{}: what is inside a folder plug-in is no asset of its own",
                request.path
            );
        }
        if !file.exists() {
            return Ok(None);
        }
        let meta = unbound_assets::new_meta::meta_path(&file);
        // A new .meta naming a project's ScriptedImporter, whose fields the managed side writes.
        let mut own_section = false;
        let new_meta = !meta.exists();
        if new_meta {
            anyhow::ensure!(
                self.editable_roots
                    .iter()
                    .any(|root| file.starts_with(root)),
                "{} is in a read-only package: the Editor imports nothing there",
                request.path
            );
            anyhow::ensure!(
                self.new_meta_measured,
                "Unbound has not measured the .meta files this release's Editor writes: {} is left without one",
                request.path
            );
            let importer = match request.main {
                Some(main) => unbound_assets::new_meta::NewImporter::NativeFormat { main },
                None => {
                    let rejected_uitk = !file.is_dir() && is_rejected_uitk(self, &file);
                    let special_default = !file.is_dir()
                        && unbound_project::assetdb::is_special_default_imported_folder(
                            &request.path,
                        );
                    if special_default {
                        Some(unbound_assets::new_meta::NewImporter::Default)
                    } else if rejected_uitk {
                        None
                    } else {
                        unbound_assets::new_meta::importer_for(&file, file.is_dir()).or_else(|| {
                            (!file.is_dir())
                                .then(|| project_new_importer(&file))
                                .flatten()
                        })
                    }
                    .with_context(|| {
                        format!(
                            "Unbound does not know the .meta file the Editor writes for {} yet",
                            request.path
                        )
                    })?
                }
            };
            own_section = matches!(
                importer,
                unbound_assets::new_meta::NewImporter::ProjectScripted { .. }
            );
            if request.baked
                && self.new_meta.mode_2d
                && importer == unbound_assets::new_meta::NewImporter::Texture
            {
                tracing::warn!(
                    "{}: in a 2D project the Editor imports a new texture as sprites; what it writes for a bake's image is not measured, so Unbound gives it a Default texture's .meta",
                    request.path
                );
            }
            let empty_claimed = HashMap::new();
            let empty_gone = HashSet::new();
            let guid =
                self.guid_for_new_meta(&request.path, db, taken, &empty_claimed, &empty_gone);
            // A new texture ImportAsset or a Refresh imports gets the sprites of the 2D mode as at
            // the project's import (matches the Unity 6000.0.71f1 Editor, tests/projects/spritemeta
            // session.*); a bake's image a Default texture's section (unmeasured in the 2D mode).
            let context = if request.baked {
                self.new_meta.in_3d()
            } else {
                self.new_meta.clone()
            };
            std::fs::write(
                &meta,
                unbound_assets::new_meta::text(importer, guid, &file, &context),
            )?;
        }
        let unbound_project::assetdb::MetaHeader {
            guid,
            labels,
            importer,
            bundle,
            execution_order,
            info,
        } = unbound_project::assetdb::read_meta_header(&meta);
        let mut guid = guid.with_context(|| format!("{}.meta has no guid", request.path))?;
        let path = normalize_unity_asset_key(&request.path);
        let owner = db
            .by_guid(guid)
            .filter(|other| {
                normalize_unity_asset_key(&other.path) != path
                    && other.file.exists()
                    && unbound_project::assetdb::read_meta_guid(
                        &unbound_assets::new_meta::meta_path(&other.file),
                    ) == Some(guid)
            })
            .map(|other| other.path.clone())
            .or_else(|| taken.get(&guid).filter(|other| **other != path).cloned());
        let mut conflict = None;
        if let Some(owner) = owner {
            anyhow::ensure!(
                !self.read_only,
                "cannot rewrite duplicate GUID {} for {} (already owned by {}) in read-only project",
                guid,
                request.path,
                owner
            );
            let fresh = unbound_assets::new_meta::new_guid();
            // Written again with LF, as the Editor writes a .meta (tests/projects/projectwrites 06.crlf).
            let text = std::fs::read_to_string(&meta)?.replace("\r\n", "\n");
            let (line, rest) = text
                .match_indices("guid: ")
                .map(|(at, _)| at)
                .find(|&at| at == 0 || text.as_bytes()[at - 1] == b'\n')
                .map(|at| text.split_at(at))
                .context("no guid line")?;
            let after = rest.find(['\r', '\n']).unwrap_or(rest.len());
            std::fs::write(&meta, format!("{line}guid: {fresh}{}", &rest[after..]))?;
            conflict = Some((guid, owner));
            guid = fresh;
        }
        Ok(Some((
            unbound_project::assetdb::Asset {
                guid,
                path: request.path.clone(),
                is_folder: file.is_dir(),
                file,
                labels,
                importer,
                bundle,
                execution_order,
                info,
            },
            conflict,
            own_section,
            new_meta,
        )))
    }

    /// Writes the `.meta` of every file and folder of the project's own assets that has none, as
    /// the Editor imports them (the project's ScriptedImporters taking the extensions they
    /// declare, once known: [`project_new_importer`]), the files left without one warned when
    /// `warn`. Returns the files given one, and those whose `.meta` names a project's
    /// ScriptedImporter (its fields for the managed side to write).
    pub(super) fn write_new_metas(
        &self,
        warn: bool,
        extra_claimed: &HashMap<Guid, String>,
        gone_paths: &HashSet<String>,
    ) -> (Vec<PathBuf>, std::collections::HashSet<PathBuf>) {
        let own_sections = std::cell::RefCell::new(std::collections::HashSet::new());
        if !self.new_meta_measured || self.read_only {
            return (Vec::new(), Default::default());
        }
        let db = self.db();
        let mut batch_taken: HashMap<Guid, String> = HashMap::new();
        let mut guid_for = |file: &Path| {
            let Some(asset_path) = self.asset_path_of(file) else {
                return unbound_assets::new_meta::new_guid();
            };
            let guid =
                self.guid_for_new_meta(&asset_path, &db, &batch_taken, extra_claimed, gone_paths);
            batch_taken.insert(guid, normalize_unity_asset_key(&asset_path));
            guid
        };
        let project = |file: &Path| {
            let importer = project_new_importer(file);
            if matches!(
                importer,
                Some(unbound_assets::new_meta::NewImporter::ProjectScripted { .. })
            ) {
                own_sections.borrow_mut().insert(file.to_path_buf());
            }
            importer
        };
        let skip_builtin = |file: &Path| is_rejected_uitk(self, file);
        let written = if warn {
            unbound_assets::new_meta::import_roots_with_guids(
                &self.editable_roots,
                &self.new_meta,
                unbound_project::assetdb::is_hidden,
                &project,
                &skip_builtin,
                &mut guid_for,
            )
            .written
        } else {
            self.editable_roots
                .iter()
                .filter(|root| root.is_dir())
                .flat_map(|root| {
                    unbound_assets::new_meta::import_new_with_guids(
                        root,
                        &self.new_meta,
                        unbound_project::assetdb::is_hidden,
                        &project,
                        &skip_builtin,
                        &mut guid_for,
                    )
                    .written
                })
                .collect()
        };
        let files = written.iter().map(|meta| meta.with_extension("")).collect();
        (files, own_sections.into_inner())
    }

    /// `result` of importing `path` marked when the path's new `.meta` names a project's
    /// ScriptedImporter (`own_sections`: [`Self::write_new_metas`]).
    pub(super) fn mark_own_section(
        &self,
        path: &str,
        result: &mut serde_json::Value,
        own_sections: &std::collections::HashSet<PathBuf>,
    ) {
        if result.get("error").is_none()
            && self
                .file_of(path)
                .is_some_and(|file| own_sections.contains(&file))
        {
            result["ownSection"] = json!(true);
        }
    }

    /// The files left without a `.meta` as the project opened whose importer the project's
    /// ScriptedImporters decide, now that they are known: given their `.meta` and listed (the
    /// other assets are not read again). Each result names its path.
    pub(super) fn import_found(&self) -> Vec<serde_json::Value> {
        // What still gets none was warned of as the project opened.
        let empty_claimed = HashMap::new();
        let empty_gone = HashSet::new();
        let (files, own_sections) = self.write_new_metas(false, &empty_claimed, &empty_gone);
        let new_files: std::collections::HashSet<PathBuf> = files.iter().cloned().collect();
        let requests: Vec<ImportPath> = files
            .iter()
            .filter_map(|file| self.asset_path_of(file))
            .map(|path| ImportPath {
                path,
                main: None,
                baked: false,
            })
            .collect();
        let results = self.import_paths(&requests);
        requests
            .iter()
            .zip(results)
            .map(|(request, mut result)| {
                result["path"] = json!(request.path);
                self.mark_own_section(&request.path, &mut result, &own_sections);
                if result.get("error").is_none()
                    && self
                        .file_of(&request.path)
                        .is_some_and(|file| new_files.contains(&file))
                {
                    result["newMeta"] = json!(true);
                }
                result
            })
            .collect()
    }

    /// Writes `.meta` files for a pre-collected list of [`unbound_assets::new_meta::MissingMeta`]
    /// entries, sharing GUID-reuse and `ScriptedImporter` tracking with [`Self::write_new_metas`].
    pub(super) fn write_missing_metas_from_list(
        &self,
        missing: Vec<unbound_assets::new_meta::MissingMeta>,
        warn: bool,
        extra_claimed: &HashMap<Guid, String>,
        gone_paths: &HashSet<String>,
    ) -> (Vec<PathBuf>, std::collections::HashSet<PathBuf>) {
        if missing.is_empty() || !self.new_meta_measured || self.read_only {
            return (Vec::new(), Default::default());
        }
        let own_sections = std::cell::RefCell::new(std::collections::HashSet::new());
        let db = self.db();
        let mut batch_taken: HashMap<Guid, String> = HashMap::new();
        let mut guid_for = |file: &Path| {
            let Some(asset_path) = self.asset_path_of(file) else {
                return unbound_assets::new_meta::new_guid();
            };
            let guid =
                self.guid_for_new_meta(&asset_path, &db, &batch_taken, extra_claimed, gone_paths);
            batch_taken.insert(guid, normalize_unity_asset_key(&asset_path));
            guid
        };
        let project = |file: &Path| {
            let importer = project_new_importer(file);
            if matches!(
                importer,
                Some(unbound_assets::new_meta::NewImporter::ProjectScripted { .. })
            ) {
                own_sections.borrow_mut().insert(file.to_path_buf());
            }
            importer
        };
        let skip_builtin = |file: &Path| is_rejected_uitk(self, file);
        let written = unbound_assets::new_meta::import_missing_with_guids(
            missing,
            warn,
            &self.new_meta,
            &project,
            &skip_builtin,
            &mut guid_for,
        )
        .written;
        let files = written.iter().map(|meta| meta.with_extension("")).collect();
        (files, own_sections.into_inner())
    }

    /// Evaluates watcher-reported `dirty_paths` incrementally without walking unchanged subtrees.
    /// Returns `None` when a full Tier 2 fallback scan is required (symlink detected, watched
    /// directory deleted/renamed/recreated, or subtree watch attachment failed).
    #[allow(clippy::type_complexity)]
    pub(super) fn try_incremental_refresh_delta(
        &self,
        watcher: &crate::asset_watch::AssetRefreshWatcher,
        roots: &[unbound_project::assetdb::Root<'_>],
        mut dirty_paths: HashSet<PathBuf>,
    ) -> Option<(
        Vec<String>,
        Vec<unbound_project::assetdb::Asset>,
        Vec<unbound_assets::new_meta::MissingMeta>,
        Vec<(String, (u128, u64, u64), u128)>,
        HashSet<PathBuf>,
    )> {
        if dirty_paths.is_empty() {
            return Some((
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                HashSet::new(),
            ));
        }
        let db = self.db();
        let scan_started_ns = unbound_project::assetdb::now_unix_ns();
        let mut changed_set: HashSet<String> = HashSet::new();
        let mut gone_map: HashMap<String, unbound_project::assetdb::Asset> = HashMap::new();
        let mut missing_map: HashMap<PathBuf, bool> = HashMap::new();
        let mut reverified: Vec<(String, (u128, u64, u64), u128)> = Vec::new();
        // Preserve physical watcher paths, including files with arbitrary suffixes or no
        // .meta. Directory notifications can stand for a whole newly attached subtree.
        let mut subtree_files = Vec::new();
        let mut checked_pairs: HashSet<PathBuf> = HashSet::new();
        let mut untracked_non_meta_vpaths: HashSet<String> = HashSet::new();

        for path in &dirty_paths {
            let Some(root) = roots.iter().find(|r| path.starts_with(r.dir)) else {
                continue;
            };
            let Ok(rel) = path.strip_prefix(root.dir) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                if !std::fs::symlink_metadata(root.dir)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
                {
                    return None;
                }
                continue;
            }
            let comps: Vec<&std::ffi::OsStr> = rel
                .components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(s) => Some(s),
                    _ => None,
                })
                .collect();
            if comps.is_empty()
                || comps
                    .iter()
                    .any(|c| unbound_project::assetdb::is_hidden(&c.to_string_lossy()))
            {
                continue;
            }
            let mut ancestor = root.dir.to_path_buf();
            let mut inside_plugin = false;
            for comp in &comps[..comps.len() - 1] {
                ancestor.push(comp);
                if unbound_assets::new_meta::is_folder_plugin(&ancestor) {
                    inside_plugin = true;
                    break;
                }
            }
            if inside_plugin {
                continue;
            }

            let is_editable = !self.read_only && self.editable_roots.iter().any(|r| r == root.dir);
            let is_meta = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("meta"));

            if !is_meta {
                let vpath = format!("{}/{}", root.virtual_path, unbound_project::unity_path(rel));
                match db.by_path(&vpath) {
                    Some(a) if a.is_folder => {
                        // A tracked directory received a filesystem event (deleted, moved,
                        // replaced by a regular file, or recreated): fall back to one clean
                        // Tier 2 scan and resync watches so nested descendants are never
                        // orphaned or missed.
                        return None;
                    }
                    None => {
                        untracked_non_meta_vpaths.insert(vpath);
                    }
                    Some(_) => {}
                }
            }

            match std::fs::symlink_metadata(path) {
                Ok(lmeta) => {
                    if lmeta.file_type().is_symlink() {
                        self.has_symlinks.store(true, Ordering::Relaxed);
                        return None;
                    }
                    if lmeta.is_dir() {
                        if is_meta {
                            return None;
                        }
                        if !unbound_assets::new_meta::is_folder_plugin(path) {
                            if !watcher.watch_subtree(path) {
                                return None;
                            }
                            let (sub_metas, sub_missing, saw_sym) =
                                unbound_project::assetdb::scan_subtree_entries(
                                    root.dir,
                                    &root.virtual_path,
                                    path,
                                    is_editable,
                                    unbound_assets::new_meta::is_folder_plugin,
                                );
                            if saw_sym {
                                self.has_symlinks.store(true, Ordering::Relaxed);
                                return None;
                            }
                            for (sub_vpath, sub_meta, sub_file, sub_is_dir) in sub_metas {
                                let (is_chg, rev) = db.check_asset_meta_changed(
                                    &sub_vpath,
                                    &sub_meta,
                                    sub_is_dir,
                                    true,
                                    scan_started_ns,
                                );
                                if is_chg {
                                    changed_set.insert(sub_vpath.clone());
                                }
                                if let Some((s, v)) = rev {
                                    reverified.push((sub_vpath.clone(), s, v));
                                }
                                subtree_files.push(sub_file);
                            }
                            for (sub_file, special_default) in sub_missing {
                                subtree_files.push(sub_file.clone());
                                missing_map.insert(sub_file, special_default);
                            }
                        }
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }

            let (asset_file, meta_file) = if is_meta {
                (path.with_extension(""), path.clone())
            } else {
                (path.clone(), unbound_assets::new_meta::meta_path(path))
            };
            if !checked_pairs.insert(asset_file.clone()) {
                continue;
            }
            let Ok(asset_rel) = asset_file.strip_prefix(root.dir) else {
                continue;
            };
            if asset_rel.as_os_str().is_empty() {
                continue;
            }
            let asset_vpath = format!(
                "{}/{}",
                root.virtual_path,
                unbound_project::unity_path(asset_rel)
            );
            let asset_lmeta = std::fs::symlink_metadata(&asset_file);
            if let Ok(ref m) = asset_lmeta
                && m.file_type().is_symlink()
            {
                self.has_symlinks.store(true, Ordering::Relaxed);
                return None;
            }
            let meta_lmeta = std::fs::symlink_metadata(&meta_file);
            if let Ok(ref m) = meta_lmeta
                && m.file_type().is_symlink()
            {
                self.has_symlinks.store(true, Ordering::Relaxed);
                return None;
            }

            let asset_exists = asset_lmeta.is_ok();
            let meta_exists = meta_lmeta.is_ok();

            if !asset_exists {
                if let Some(known) = db.by_path(&asset_vpath)
                    && known.file == asset_file
                {
                    gone_map.insert(normalize_unity_asset_key(&known.path), known.clone());
                }
            } else if meta_exists {
                let meta_was_dirty = dirty_paths.contains(&meta_file);
                let asset_is_dir = asset_lmeta.as_ref().is_ok_and(|m| m.is_dir());
                let (is_chg, rev) = db.check_asset_meta_changed(
                    &asset_vpath,
                    &meta_file,
                    asset_is_dir,
                    meta_was_dirty,
                    scan_started_ns,
                );
                if is_chg {
                    changed_set.insert(asset_vpath.clone());
                }
                if let Some((s, v)) = rev {
                    reverified.push((asset_vpath.clone(), s, v));
                }
            } else {
                if is_editable {
                    let special_default =
                        unbound_project::assetdb::is_special_default_imported_folder(&asset_vpath);
                    missing_map.insert(asset_file, special_default);
                }
            }
        }

        if db.has_any_descendant_of(&untracked_non_meta_vpaths) {
            // A `.meta`-less directory with tracked descendants was moved, deleted, or replaced:
            // fall back to Tier 2 so its descendants are never orphaned.
            return None;
        }

        let mut changed: Vec<String> = changed_set.into_iter().collect();
        changed.sort();
        let mut missing_metas: Vec<unbound_assets::new_meta::MissingMeta> = missing_map
            .into_iter()
            .map(
                |(path, special_default)| unbound_assets::new_meta::MissingMeta {
                    path,
                    special_default,
                },
            )
            .collect();
        missing_metas.sort_by(|a, b| a.path.cmp(&b.path));
        let gone: Vec<unbound_project::assetdb::Asset> = gone_map.into_values().collect();
        dirty_paths.extend(subtree_files);
        Some((changed, gone, missing_metas, reverified, dirty_paths))
    }

    /// AssetDatabase.Refresh as the Editor refreshes: every new file and folder of the project's
    /// own assets imported (a `.meta` written), and what changed on disk without the
    /// AssetDatabase imported again (assets deleted, copied with their `.meta`, `.meta` files
    /// edited: tests/projects/projectwrites 07.outside), a copy whose `.meta` repeats another
    /// asset's GUID getting a new one. Read-only packages do not change in a session and are not
    /// looked at. Returns each path that changed: what it is now, or for a gone asset its former
    /// GUID as `removed` (none when the GUID is listed again elsewhere: the asset moved).
    pub(crate) fn refresh_assets(&self) -> Vec<serde_json::Value> {
        let (assets, shaders) = self.refresh_with_shader_changes(false);
        if shaders {
            self.pending_managed_shader_refresh
                .store(true, Ordering::Release);
        }
        assets
    }

    pub(super) fn refresh_for_managed(&self) -> (Vec<serde_json::Value>, bool) {
        let (assets, shaders) = self.refresh_with_shader_changes(false);
        let pending = self
            .pending_managed_shader_refresh
            .swap(false, Ordering::AcqRel);
        (assets, shaders || pending)
    }

    #[cfg(test)]
    pub(super) fn refresh_assets_impl(&self, force_full: bool) -> Vec<serde_json::Value> {
        self.refresh_with_shader_changes(force_full).0
    }

    pub(super) fn refresh_with_shader_changes(
        &self,
        force_full: bool,
    ) -> (Vec<serde_json::Value>, bool) {
        let roots: Vec<_> = self
            .asset_roots
            .iter()
            .filter(|(dir, _)| self.scan_roots.contains(dir))
            .map(|(dir, path)| unbound_project::assetdb::Root {
                dir,
                virtual_path: path.clone(),
            })
            .collect();

        // Tier 1: O(changed) watcher-backed incremental delta when healthy and symlink-free.
        let incremental = if !force_full && !self.has_symlinks.load(Ordering::Relaxed) {
            self.asset_watcher.as_ref().and_then(|watcher| {
                let dirty = watcher.drain_dirty()?;
                let res = self.try_incremental_refresh_delta(watcher, &roots, dirty);
                if res.is_none() {
                    watcher.mark_needs_full_scan();
                }
                res
            })
        } else {
            None
        };

        let (mut changed, mut gone, missing_metas, reverified, dirty_files) = match incremental {
            Some((changed, gone, missing_metas, reverified, dirty_files)) => {
                (changed, gone, missing_metas, reverified, Some(dirty_files))
            }
            None => {
                // Tier 2: single-pass parallel incremental scan (fallback for non-Linux, read-only,
                // symlinks, watcher overflow, directory deletion/rename, or explicit full refresh).
                if let Some(watcher) = &self.asset_watcher {
                    let _ = watcher.resync_before_full_scan();
                }
                let db = self.db();
                let delta = unbound_project::assetdb::scan_changes_and_missing(
                    &db,
                    &roots,
                    |dir| !self.read_only && self.editable_roots.iter().any(|r| r == dir),
                    unbound_assets::new_meta::is_folder_plugin,
                );
                self.has_symlinks
                    .store(delta.saw_symlinks, Ordering::Relaxed);
                let missing = delta
                    .missing_metas
                    .into_iter()
                    .map(
                        |(path, special_default)| unbound_assets::new_meta::MissingMeta {
                            path,
                            special_default,
                        },
                    )
                    .collect();
                (delta.changed, delta.gone, missing, delta.reverified, None)
            }
        };

        // Fast no-op return when nothing changed on disk.
        if changed.is_empty() && gone.is_empty() && missing_metas.is_empty() {
            if !reverified.is_empty() {
                self.mark_metas_verified(&reverified);
            }
            let shaders = self.sync_shader_sources_after_refresh(false, dirty_files.as_ref());
            return (Vec::new(), shaders);
        }

        // Inspect GUIDs already claimed by new or modified `.meta` files on disk so recreated
        // assets never reuse a GUID that moved to another path outside the AssetDatabase.
        let mut extra_claimed: HashMap<Guid, String> = HashMap::new();
        for path in &changed {
            if let Some(file) = self.file_of(path)
                && let Some(guid) = unbound_project::assetdb::read_meta_guid(
                    &unbound_assets::new_meta::meta_path(&file),
                )
            {
                extra_claimed.insert(guid, normalize_unity_asset_key(path));
            }
        }
        let gone_paths: HashSet<String> = gone
            .iter()
            .map(|asset| normalize_unity_asset_key(&asset.path))
            .collect();
        let (new_files_vec, own_sections) =
            self.write_missing_metas_from_list(missing_metas, true, &extra_claimed, &gone_paths);
        let new_files: std::collections::HashSet<PathBuf> = new_files_vec.iter().cloned().collect();
        let mut changed_keys: HashSet<String> = changed
            .iter()
            .map(|p| normalize_unity_asset_key(p))
            .collect();
        if !new_files_vec.is_empty() {
            for file in &new_files_vec {
                if let Some(path) = self.asset_path_of(file) {
                    let key = normalize_unity_asset_key(&path);
                    if changed_keys.insert(key) {
                        changed.push(path);
                    }
                }
            }
            changed.sort();
        }
        // Drop `gone` entries whose normalized key is being imported/recreated (covers both
        // recreated assets and case-only renames so `import_paths` never removes the new entry).
        gone.retain(|asset| !changed_keys.contains(&normalize_unity_asset_key(&asset.path)));
        let requests: Vec<ImportPath> = changed
            .into_iter()
            .chain(gone.iter().map(|asset| asset.path.clone()))
            .map(|path| ImportPath {
                path,
                main: None,
                baked: false,
            })
            .collect();
        let (results, shaders_invalidated) = self.import_asset_entries(&requests);
        if !reverified.is_empty() {
            self.mark_metas_verified(&reverified);
        }
        let shaders =
            self.sync_shader_sources_after_refresh(shaders_invalidated, dirty_files.as_ref());
        let gone: HashMap<&str, Guid> = gone
            .iter()
            .map(|asset| (asset.path.as_str(), asset.guid))
            .collect();
        let listed: std::collections::HashSet<String> = results
            .iter()
            .filter_map(|r| {
                r["guid"]
                    .as_str()
                    .filter(|g| !g.is_empty())
                    .map(str::to_string)
            })
            .collect();
        let assets = requests
            .iter()
            .zip(results)
            .map(|(request, mut result)| {
                result["path"] = json!(request.path);
                self.mark_own_section(&request.path, &mut result, &own_sections);
                if result.get("error").is_none()
                    && self
                        .file_of(&request.path)
                        .is_some_and(|file| new_files.contains(&file))
                {
                    result["newMeta"] = json!(true);
                }
                if let Some(guid) = gone
                    .get(request.path.as_str())
                    .filter(|_| result.get("error").is_none())
                {
                    let guid = guid.to_string();
                    if !listed.contains(&guid) {
                        result["removed"] = json!(guid);
                    }
                }
                result
            })
            .collect();
        (assets, shaders)
    }
}

#[derive(Deserialize)]
pub(super) struct ImportPath {
    pub(super) path: String,
    #[serde(default)]
    pub(super) main: Option<i64>,
    /// A bake's image (a lightmap's, a reflection's), whose importer the bake sets next.
    #[serde(default)]
    pub(super) baked: bool,
}
