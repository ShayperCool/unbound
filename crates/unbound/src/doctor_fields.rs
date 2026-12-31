//! Field consumption is supplied by the serialized readers, through the diagnostic host's
//! private tracked nodes. This module inventories input paths and aggregates the difference.
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use unbound_yaml::{Document, Value};

const PREFAB_INSTANCE_CLASS: i32 = 1001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SerializedKind {
    Yaml,
    Binary,
    Bundle,
}

#[derive(Default)]
struct FieldTable(BTreeMap<i32, BTreeMap<String, BTreeMap<String, Field>>>);

impl FieldTable {
    fn record(&mut self, class_id: i32, type_name: &str, path: &str, asset: &str) {
        if let Some(field) = self
            .0
            .get_mut(&class_id)
            .and_then(|by_type| by_type.get_mut(type_name))
            .and_then(|by_path| by_path.get_mut(path))
        {
            field.count += 1;
            if asset < field.example_asset.as_str() {
                field.example_asset.clear();
                field.example_asset.push_str(asset);
            }
            return;
        }
        let field = Field {
            class_id,
            type_name: type_name.to_owned(),
            path: path.to_owned(),
            count: 1,
            example_asset: asset.to_owned(),
            reason: reason(type_name, path).map(String::from),
        };
        let by_type = self.0.entry(class_id).or_default();
        let by_path = match by_type.get_mut(type_name) {
            Some(map) => map,
            None => by_type.entry(type_name.to_owned()).or_default(),
        };
        by_path.insert(path.to_owned(), field);
    }

    fn merge(&mut self, other: Self) {
        for (class_id, by_type) in other.0 {
            let target_by_type = self.0.entry(class_id).or_default();
            for (type_name, by_path) in by_type {
                let target_by_path = target_by_type.entry(type_name).or_default();
                for (path, incoming) in by_path {
                    match target_by_path.get_mut(&path) {
                        Some(existing) => {
                            existing.count += incoming.count;
                            if incoming.example_asset < existing.example_asset {
                                existing.example_asset = incoming.example_asset;
                            }
                        }
                        None => {
                            target_by_path.insert(path, incoming);
                        }
                    }
                }
            }
        }
    }

    fn into_values(self) -> impl Iterator<Item = Field> {
        self.0.into_values().flat_map(|by_type| {
            by_type
                .into_values()
                .flat_map(|by_path| by_path.into_values())
        })
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(test)]
    fn get(&self, class_id: i32, type_name: &str, path: &str) -> Option<&Field> {
        self.0.get(&class_id)?.get(type_name)?.get(path)
    }

    #[cfg(test)]
    fn values(&self) -> impl Iterator<Item = &Field> {
        self.0
            .values()
            .flat_map(|by_type| by_type.values().flat_map(|by_path| by_path.values()))
    }
}

/// Only authoring metadata belongs here. Runtime values, even zero or empty ones, stay visible.
/// Each exception has an explicit reason reviewed alongside the code.
const NO_RUNTIME_EFFECT: &[(&str, &str)] = &[(
    "m_EditorHideFlags",
    "Editor inspector visibility metadata; no Play Mode property",
)];

const META_NO_RUNTIME_EFFECT: &[(&str, &str)] = &[
    (
        "fileFormatVersion",
        "Metadata envelope format marker; contains no importer option or runtime property",
    ),
    (
        "folderAsset",
        "Marks an asset database folder; no imported object data",
    ),
    (
        "timeCreated",
        "Authoring creation timestamp; no runtime property",
    ),
    (
        "licenseType",
        "Authoring license label; no runtime property",
    ),
];

fn reason(type_name: &str, path: &str) -> Option<&'static str> {
    NO_RUNTIME_EFFECT
        .iter()
        .chain(
            META_NO_RUNTIME_EFFECT
                .iter()
                .filter(|_| type_name == "Meta"),
        )
        .find_map(|(field, reason)| (*field == path).then_some(*reason))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Field {
    class_id: i32,
    type_name: String,
    path: String,
    count: usize,
    example_asset: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    known_no_runtime_effect: Vec<Field>,
    unread_may_change_behaviour: Vec<Field>,
    incomplete: Vec<Json>,
    objects: usize,
    dependencies: Vec<Json>,
    #[serde(skip_serializing)]
    pub realtime_gi: Vec<super::lighting::Entry>,
}

impl Report {
    pub(super) fn print(&self) {
        self.print_named("Serialized fields");
        super::lighting::print(&self.realtime_gi);
    }

    fn print_named(&self, title: &str) {
        println!(
            "\n{title}: {} unread paths may change behaviour, {} authoring metadata paths with no runtime effect ({} objects analyzed, {} incomplete readers/files).",
            self.unread_may_change_behaviour.len(),
            self.known_no_runtime_effect.len(),
            self.objects,
            self.incomplete.len()
        );
        for field in self.unread_may_change_behaviour.iter().take(12) {
            println!(
                "  {} (class {}).{}: {} objects, e.g. {}",
                field.type_name, field.class_id, field.path, field.count, field.example_asset
            );
        }
        if self.unread_may_change_behaviour.len() > 12 {
            println!("  --json lists all paths and the reasons for metadata exceptions");
        }
        for dependency in self.dependencies.iter().take(12) {
            println!("  dependency: {dependency}");
        }
        for issue in self.incomplete.iter().take(5) {
            println!("  incomplete: {issue}");
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderResult {
    file_id: i64,
    consumed: HashSet<String>,
    error: Option<String>,
    dependency: Option<String>,
    lighting: Option<super::lighting::Input>,
}

fn push_field_path(buf: &mut String, key: &str) {
    if !buf.is_empty() {
        buf.push('.');
    }
    for ch in key.chars() {
        if matches!(ch, '.' | '[' | ']' | '\\') {
            buf.push('\\');
        }
        buf.push(ch);
    }
}

fn paths(value: &Value, buf: &mut String, out: &mut HashSet<String>) {
    match value {
        Value::Map(map) if !map.is_empty() => {
            let saved = buf.len();
            for (name, child) in &map.0 {
                push_field_path(buf, name);
                paths(child, buf, out);
                buf.truncate(saved);
            }
        }
        Value::Seq(items) if !items.is_empty() => {
            let saved = buf.len();
            buf.push_str("[]");
            let mut added_leaf = false;
            for child in items {
                match child {
                    Value::Map(m) if !m.is_empty() => paths(child, buf, out),
                    Value::Seq(s) if !s.is_empty() => paths(child, buf, out),
                    _ if !added_leaf => {
                        added_leaf = true;
                        if !out.contains(buf.as_str()) {
                            out.insert(buf.clone());
                        }
                    }
                    _ => {}
                }
            }
            buf.truncate(saved);
        }
        _ => {
            if !out.contains(buf.as_str()) {
                out.insert(buf.clone());
            }
        }
    }
}

fn collect_paths(value: &Value) -> HashSet<String> {
    let mut present = HashSet::new();
    let mut buf = String::with_capacity(64);
    paths(value, &mut buf, &mut present);
    present
}

struct JsonNode<'a>(&'a Value);

impl Serialize for JsonNode<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap, SerializeSeq};
        match self.0 {
            Value::Null => serializer.serialize_unit(),
            Value::Scalar(s) => serializer.serialize_str(s),
            Value::Bytes(b) => serializer.serialize_str(&unbound_yaml::to_lower_hex(b)),
            Value::Seq(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&JsonNode(item))?;
                }
                seq.end()
            }
            Value::Map(map) => {
                let mut m = serializer.serialize_map(Some(map.0.len()))?;
                for (k, v) in &map.0 {
                    m.serialize_entry(k, &JsonNode(v))?;
                }
                m.end()
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FieldCoverageRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<&'a str>,
    class_id: i32,
    file_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_guid: Option<&'a str>,
    type_name: &'a str,
    body: JsonNode<'a>,
}

trait PathSet {
    fn contains_path(&self, path: &str) -> bool;
}

impl PathSet for HashSet<String> {
    fn contains_path(&self, path: &str) -> bool {
        self.contains(path)
    }
}

impl PathSet for BTreeSet<String> {
    fn contains_path(&self, path: &str) -> bool {
        self.contains(path)
    }
}

fn add_unread_paths<S: PathSet>(
    class_id: i32,
    type_name: &str,
    asset: &str,
    present: &HashSet<String>,
    consumed: &S,
    fields: &mut FieldTable,
) {
    for path in present {
        let mut scalar_sequence = path.as_str();
        let mut read = consumed.contains_path(scalar_sequence);
        while !read && let Some(parent) = scalar_sequence.strip_suffix("[]") {
            read = consumed.contains_path(parent);
            scalar_sequence = parent;
        }
        if !read {
            fields.record(class_id, type_name, path, asset);
        }
    }
}

fn add_unread<S: PathSet>(doc: &Document, asset: &str, consumed: &S, fields: &mut FieldTable) {
    let present = collect_paths(&doc.body);
    add_unread_paths(
        doc.class_id,
        &doc.type_name,
        asset,
        &present,
        consumed,
        fields,
    );
}

/// Inspect a file's header once; when it is Unity YAML, a binary serialized file or a UnityFS
/// AssetBundle, read the rest of the already-open file and return its classification and bytes.
pub(super) fn read_serialized_file(
    path: &std::path::Path,
) -> Option<Result<(SerializedKind, Vec<u8>)>> {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            return Some(Err(error).with_context(|| format!("opening {}", path.display())));
        }
    };
    let mut header = [0u8; 48];
    let n = match file.read(&mut header) {
        Ok(n) => n,
        Err(error) => return Some(Err(error).context("reading serialized header")),
    };
    let yaml = header[..n]
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(&header[..n])
        .starts_with(b"%YAML 1.1");
    let bundle = header[..n].starts_with(b"UnityFS\0");
    let (binary, file_len) = if !yaml && !bundle && n >= 20 {
        let version = u32::from_be_bytes(header[8..12].try_into().unwrap());
        let length = file.metadata().ok()?.len();
        let declared = if version >= 22 && n >= 48 {
            u64::from_be_bytes(header[24..32].try_into().unwrap())
        } else {
            u32::from_be_bytes(header[4..8].try_into().unwrap()) as u64
        };
        (
            (9..=100).contains(&version) && declared == length,
            Some(length),
        )
    } else {
        (false, None)
    };
    let kind = if yaml {
        SerializedKind::Yaml
    } else if bundle {
        SerializedKind::Bundle
    } else if binary {
        SerializedKind::Binary
    } else {
        return None;
    };
    let capacity = file_len
        .or_else(|| file.metadata().ok().map(|m| m.len()))
        .map(|len| len as usize)
        .unwrap_or(n);
    let mut bytes = Vec::with_capacity(capacity.max(n));
    bytes.extend_from_slice(&header[..n]);
    if let Err(error) = file.read_to_end(&mut bytes) {
        return Some(Err(error.into()));
    }
    Some(Ok((kind, bytes)))
}

pub(super) fn parse_non_yaml(kind: SerializedKind, bytes: &[u8]) -> Result<Vec<Document>> {
    match kind {
        SerializedKind::Binary => unbound_assets::serialized::documents(bytes),
        SerializedKind::Bundle => {
            let archive = unbound_assets::bundle::Bundle::parse(bytes)?;
            let mut documents = Vec::new();
            for file in archive.serialized_files() {
                documents.extend(archive.raw_documents(&file.path)?);
            }
            Ok(documents)
        }
        SerializedKind::Yaml => unreachable!("YAML is scanned directly"),
    }
}

/// Recognize a serialized file by its header, rather than guessing from an extension. Source
/// images, audio and models are left to their importers. A recognized but unreadable file is an
/// explicit scan failure, including binary files without the type trees needed for a field audit.
#[cfg(test)]
pub(super) fn read_documents(path: &std::path::Path) -> Option<Result<Vec<Document>>> {
    read_with(path, false, None, &mut |_, _| {})
}

fn read_with(
    path: &std::path::Path,
    prepare: bool,
    tag_manager_version: Option<unbound_compat::UnityVersion>,
    observe: &mut dyn FnMut(&mut Document, &str),
) -> Option<Result<Vec<Document>>> {
    let input = read_serialized_file(path)?;
    Some((|| {
        let (kind, bytes) = input?;
        if kind == SerializedKind::Yaml
            && let Some(version) = tag_manager_version
        {
            return unbound_project::settings::read_tag_manager_documents(path, Some(version));
        }
        let mut documents = match kind {
            SerializedKind::Yaml => {
                let text = std::str::from_utf8(&bytes).context("YAML encoding")?;
                unbound_yaml::parse_documents(text.strip_prefix('\u{feff}').unwrap_or(text))?
            }
            SerializedKind::Binary => unbound_assets::serialized::documents(&bytes)?,
            SerializedKind::Bundle => {
                let archive = unbound_assets::bundle::Bundle::parse(&bytes)?;
                let mut documents = Vec::new();
                for file in archive.serialized_files() {
                    let mut docs = archive.raw_documents(&file.path)?;
                    for doc in &mut docs {
                        observe(doc, &format!("bundle:{}", file.path));
                    }
                    if prepare {
                        archive.prepare_documents(&mut docs)?;
                    }
                    documents.extend(docs);
                }
                return Ok(documents);
            }
        };
        for doc in &mut documents {
            observe(doc, "");
        }
        Ok(documents)
    })())
}

struct PreparedDoc {
    class_id: i32,
    file_id: i64,
    type_name: String,
    file_guid: String,
    native_paths: BTreeSet<String>,
    present: HashSet<String>,
}

enum PreparedAsset<'a> {
    Skip,
    Error(&'a str, String),
    Ready {
        asset: &'a unbound_project::assetdb::Asset,
        request_bytes: Vec<u8>,
        docs: Vec<PreparedDoc>,
    },
}

fn prepare_asset<'a>(
    asset: &'a unbound_project::assetdb::Asset,
    supported: &BTreeSet<i32>,
) -> PreparedAsset<'a> {
    let Some(input) = read_serialized_file(&asset.file) else {
        return PreparedAsset::Skip;
    };
    let (kind, bytes) = match input {
        Ok(v) => v,
        Err(error) => return PreparedAsset::Error(&asset.path, error.to_string()),
    };
    let prepared: Result<Option<(Vec<u8>, Vec<PreparedDoc>)>> = (|| match kind {
        SerializedKind::Bundle => {
            let archive = unbound_assets::bundle::Bundle::parse(&bytes)?;
            let mut documents = Vec::new();
            let mut original = Vec::new();
            let mut native_reads = Vec::new();
            for file in archive.serialized_files() {
                let mut docs = archive.raw_documents(&file.path)?;
                let file_guid = format!("bundle:{}", file.path);
                for doc in &mut docs {
                    let reads = unbound_yaml::reads::FieldReads::default();
                    reads.track(&mut doc.body);
                    original.push(doc.clone());
                    native_reads.push((reads, file_guid.clone()));
                }
                archive.prepare_documents(&mut docs)?;
                documents.extend(docs);
            }
            let selected: Vec<_> = documents
                .into_iter()
                .zip(original)
                .zip(native_reads)
                .filter(|((d, _), _)| !d.stripped && supported.contains(&d.class_id))
                .collect();
            let (pairs, native_reads): (Vec<_>, Vec<_>) = selected.into_iter().unzip();
            let (documents, original): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
            if documents.is_empty() {
                return Ok(None);
            }
            if documents
                .iter()
                .any(|d| d.class_id == PREFAB_INSTANCE_CLASS)
            {
                unbound_scene::read_prefab_inputs(&documents);
            }
            let request: Vec<_> = documents
                .iter()
                .zip(&native_reads)
                .map(|(d, (_, file_guid))| FieldCoverageRequest {
                    context: None,
                    class_id: d.class_id,
                    file_id: d.file_id,
                    file_guid: Some(file_guid.as_str()),
                    type_name: &d.type_name,
                    body: JsonNode(&d.body),
                })
                .collect();
            let request_bytes = serde_json::to_vec(&request)?;
            let docs = original
                .into_iter()
                .zip(native_reads)
                .map(|(doc, (reads, file_guid))| {
                    let present = collect_paths(&doc.body);
                    PreparedDoc {
                        class_id: doc.class_id,
                        file_id: doc.file_id,
                        type_name: doc.type_name,
                        file_guid,
                        native_paths: reads.paths(),
                        present,
                    }
                })
                .collect();
            Ok(Some((request_bytes, docs)))
        }
        SerializedKind::Yaml | SerializedKind::Binary => {
            let mut documents = match kind {
                SerializedKind::Yaml => {
                    let text = std::str::from_utf8(&bytes).context("YAML encoding")?;
                    unbound_yaml::parse_documents(text.strip_prefix('\u{feff}').unwrap_or(text))?
                }
                SerializedKind::Binary => unbound_assets::serialized::documents(&bytes)?,
                SerializedKind::Bundle => unreachable!(),
            };
            documents.retain(|d| !d.stripped && supported.contains(&d.class_id));
            if documents.is_empty() {
                return Ok(None);
            }
            let mut has_prefab_instance = false;
            let mut native_reads: Vec<Option<unbound_yaml::reads::FieldReads>> =
                Vec::with_capacity(documents.len());
            for doc in &mut documents {
                if doc.class_id == PREFAB_INSTANCE_CLASS {
                    has_prefab_instance = true;
                    let reads = unbound_yaml::reads::FieldReads::default();
                    reads.track(&mut doc.body);
                    native_reads.push(Some(reads));
                } else {
                    native_reads.push(None);
                }
            }
            if has_prefab_instance {
                unbound_scene::read_prefab_inputs(&documents);
            }
            let request: Vec<_> = documents
                .iter()
                .map(|d| FieldCoverageRequest {
                    context: None,
                    class_id: d.class_id,
                    file_id: d.file_id,
                    file_guid: Some(""),
                    type_name: &d.type_name,
                    body: JsonNode(&d.body),
                })
                .collect();
            let request_bytes = serde_json::to_vec(&request)?;
            let docs = documents
                .into_iter()
                .zip(native_reads)
                .map(|(doc, reads)| {
                    let present = collect_paths(&doc.body);
                    PreparedDoc {
                        class_id: doc.class_id,
                        file_id: doc.file_id,
                        type_name: doc.type_name,
                        file_guid: String::new(),
                        native_paths: reads.map(|r| r.paths()).unwrap_or_default(),
                        present,
                    }
                })
                .collect();
            Ok(Some((request_bytes, docs)))
        }
    })();
    match prepared {
        Ok(Some((request_bytes, docs))) => PreparedAsset::Ready {
            asset,
            request_bytes,
            docs,
        },
        Ok(None) => PreparedAsset::Skip,
        Err(error) => PreparedAsset::Error(&asset.path, error.to_string()),
    }
}

struct ChunkAudit {
    fields: FieldTable,
    incomplete: Vec<Json>,
    dependencies: Vec<Json>,
    lighting: Vec<(String, String, i64, super::lighting::Input)>,
    objects: usize,
}

pub(super) fn report(
    project: &unbound_project::Project,
    db: &unbound_project::AssetDb,
    serialized_assets: &[&unbound_project::assetdb::Asset],
    runtime: &unbound_host::ManagedRuntime,
    supported: &BTreeSet<i32>,
) -> Result<Report> {
    let chunk_results: Result<Vec<ChunkAudit>> = serialized_assets
        .par_chunks(32)
        .map(|chunk| {
            let mut local = ChunkAudit {
                fields: FieldTable::default(),
                incomplete: Vec::new(),
                dependencies: Vec::new(),
                lighting: Vec::new(),
                objects: 0,
            };
            for asset in chunk {
                match prepare_asset(asset, supported) {
                    PreparedAsset::Skip => continue,
                    PreparedAsset::Error(path, error) => {
                        local
                            .incomplete
                            .push(json!({"asset": path, "error": error}));
                    }
                    PreparedAsset::Ready {
                        asset,
                        request_bytes,
                        docs,
                    } => {
                        let response = runtime
                            .call_raw("field-coverage", &request_bytes)
                            .with_context(|| {
                                format!("auditing serialized fields in {}", asset.path)
                            })?;
                        let results: Vec<ReaderResult> = serde_json::from_slice(&response)
                            .with_context(|| {
                                format!("decoding field-coverage for {}", asset.path)
                            })?;
                        anyhow::ensure!(
                            results.len() == docs.len(),
                            "field reader omitted an object"
                        );
                        for (doc, mut result) in docs.into_iter().zip(results) {
                            anyhow::ensure!(
                                doc.file_id == result.file_id,
                                "field reader reordered objects"
                            );
                            if let Some(input) = result.lighting {
                                let guid = if doc.file_guid.is_empty() {
                                    asset.guid.to_string()
                                } else {
                                    format!("{}:{}", asset.guid, doc.file_guid)
                                };
                                local
                                    .lighting
                                    .push((asset.path.clone(), guid, doc.file_id, input));
                            }
                            result.consumed.extend(doc.native_paths);
                            if let Some(detail) = result.dependency {
                                local.dependencies.push(json!({
                                    "asset": asset.path,
                                    "fileId": doc.file_id,
                                    "typeName": doc.type_name,
                                    "detail": detail,
                                }));
                            }
                            local.objects += 1;
                            if let Some(error) = result.error {
                                local.incomplete.push(json!({
                                    "asset": asset.path,
                                    "classId": doc.class_id,
                                    "fileId": doc.file_id,
                                    "error": error,
                                }));
                            }
                            add_unread_paths(
                                doc.class_id,
                                &doc.type_name,
                                &asset.path,
                                &doc.present,
                                &result.consumed,
                                &mut local.fields,
                            );
                        }
                    }
                }
            }
            Ok(local)
        })
        .collect();
    let mut report = Report::default();
    let mut lighting = super::lighting::Inventory::default();
    let mut fields = FieldTable::default();
    for chunk in chunk_results? {
        fields.merge(chunk.fields);
        report.incomplete.extend(chunk.incomplete);
        report.dependencies.extend(chunk.dependencies);
        report.objects += chunk.objects;
        for (path, guid, file_id, input) in chunk.lighting {
            lighting.add(&path, &guid, file_id, input);
        }
    }
    finish(&mut report, fields);
    report.realtime_gi = lighting.report(project, db, runtime)?;
    Ok(report)
}

fn finish(report: &mut Report, fields: FieldTable) {
    for field in fields.into_values() {
        if field.reason.is_some() {
            report.known_no_runtime_effect.push(field);
        } else {
            report.unread_may_change_behaviour.push(field);
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SettingsReports {
    pub importer_fields: Report,
    pub project_settings_fields: Report,
}

impl SettingsReports {
    pub(super) fn print(&self) {
        self.importer_fields.print_named("Importer fields");
        self.project_settings_fields
            .print_named("Project settings fields");
    }
}

fn read_settings_documents(
    path: &std::path::Path,
    version: Option<unbound_compat::UnityVersion>,
) -> Result<Vec<Document>> {
    let tag_manager_version = version.filter(|_| {
        path.file_name()
            .is_some_and(|name| name == "TagManager.asset")
    });
    if let Some(documents) = read_with(path, false, tag_manager_version, &mut |_, _| {}) {
        return documents;
    }
    // Some package-owned project settings use JSON despite the .asset extension. They have no
    // startup reader, but their actual fields still belong in the unread inventory.
    fn value(json: Json) -> Value {
        match json {
            Json::Null => Value::Null,
            Json::String(text) => Value::Scalar(text),
            Json::Array(items) => Value::Seq(items.into_iter().map(value).collect()),
            Json::Object(fields) => Value::Map(
                fields
                    .into_iter()
                    .map(|(key, item)| (key, value(item)))
                    .collect::<Vec<_>>()
                    .into(),
            ),
            scalar => Value::Scalar(scalar.to_string()),
        }
    }
    let text = std::fs::read_to_string(path)?;
    let json: Json = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .context("settings are neither a recognized serialized file nor valid JSON")?;
    anyhow::ensure!(
        json.is_object(),
        "JSON project settings root is not an object"
    );
    Ok(vec![Document {
        class_id: 0,
        file_id: 0,
        stripped: false,
        type_name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        body: value(json),
    }])
}

pub(super) fn settings_report(
    project: &unbound_project::Project,
    db: &unbound_project::AssetDb,
    runtime: &unbound_host::ManagedRuntime,
    target: &str,
) -> Result<SettingsReports> {
    let mut imports = Report::default();
    let mut fields = FieldTable::default();
    imports
        .incomplete
        .extend(db.problems.iter().map(|error| json!({"error": error})));
    // The Assets folder and package roots have no .meta to read.
    let mut assets: Vec<_> = db.iter().filter(|a| !a.is_root()).collect();
    assets.sort_by(|a, b| a.path.cmp(&b.path));
    let meta_chunks: Vec<_> = assets
        .par_chunks(256)
        .map(|chunk| {
            let mut local_fields = FieldTable::default();
            let mut local_incomplete = Vec::new();
            let mut local_objects = 0usize;
            for asset in chunk {
                let file = std::path::PathBuf::from(format!("{}.meta", asset.file.display()));
                let asset_path = format!("{}.meta", asset.path);
                let input = std::fs::read_to_string(&file)
                    .context("reading importer metadata")
                    .and_then(|text| unbound_yaml::parse_meta_value(&text));
                let mut body = match input {
                    Ok(body) => body,
                    Err(error) => {
                        local_incomplete
                            .push(json!({"asset": asset_path, "error": error.to_string()}));
                        continue;
                    }
                };
                let reads = unbound_yaml::reads::FieldReads::default();
                reads.track(&mut body);
                let _ = unbound_project::assetdb::meta_header(&body);
                let _ = unbound_runtime::config::execution_order(&body);
                unbound_assets::meta::read_inputs(&body, target);
                if body.get("PluginImporter").is_some() {
                    if unbound_project::plugins::is_managed_assembly(&asset.file) {
                        let plugin = unbound_project::plugins::plugin_from_meta(
                            &asset.file,
                            asset.path.clone(),
                            &body,
                        );
                        let _ = plugin.compatible_with("Editor");
                        let _ = plugin.compatible_with(target);
                    } else if asset
                        .file
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| {
                            unbound_project::plugins::NATIVE_EXTENSIONS.contains(&ext)
                        })
                    {
                        let _ = unbound_project::plugins::native_plugin_from_meta(
                            &asset.file,
                            &asset.path,
                            &body,
                        )
                        .loads_in_editor();
                    }
                }
                let consumed: HashSet<String> = reads.paths().into_iter().collect();
                local_objects += 1;
                // Audit the whole envelope as well as the importer, including folder metadata.
                // Field keys include the importer name so different importer classes cannot collide.
                let present = collect_paths(&body);
                add_unread_paths(
                    0,
                    "Meta",
                    &asset_path,
                    &present,
                    &consumed,
                    &mut local_fields,
                );
            }
            (local_fields, local_incomplete, local_objects)
        })
        .collect();
    for (local_fields, local_incomplete, local_objects) in meta_chunks {
        fields.merge(local_fields);
        imports.incomplete.extend(local_incomplete);
        imports.objects += local_objects;
    }
    finish(&mut imports, fields);
    let (result, reads) = unbound_yaml::reads::FileReads::capture(|| {
        let result = unbound_project::settings::Settings::read(&project.root);
        unbound_runtime::config::read_settings_inputs(project);
        result
    });
    result?;
    let mut settings = Report::default();
    let mut fields = FieldTable::default();
    let mut files: Vec<_> = std::fs::read_dir(project.root.join("ProjectSettings"))?
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort_by_key(|file| file.file_name());
    for file in files {
        let path = file.path();
        if path.extension().and_then(|x| x.to_str()) != Some("asset") {
            continue;
        }
        let asset = format!("ProjectSettings/{}", file.file_name().to_string_lossy());
        let documents = match read_settings_documents(&path, Some(project.version)) {
            Ok(docs) if !docs.is_empty() => docs,
            input => {
                settings
                    .incomplete
                    .push(json!({"asset": asset, "error": match input {
                        Err(error) => format!("{error:#}"), _ => "empty settings file".into(),
                    }}));
                continue;
            }
        };
        let request: Vec<_> = documents
            .iter()
            .map(|doc| FieldCoverageRequest {
                context: Some("projectSettings"),
                class_id: doc.class_id,
                file_id: doc.file_id,
                file_guid: None,
                type_name: &doc.type_name,
                body: JsonNode(&doc.body),
            })
            .collect();
        let results: Vec<ReaderResult> = runtime.call("field-coverage", &request)?;
        anyhow::ensure!(
            results.len() == documents.len(),
            "settings reader omitted an object"
        );
        for (doc, mut result) in documents.into_iter().zip(results) {
            anyhow::ensure!(
                result.file_id == doc.file_id,
                "settings reader reordered objects"
            );
            result.consumed.extend(reads.paths(&path, doc.file_id));
            if let Some(error) = result.error {
                settings
                    .incomplete
                    .push(json!({"asset": asset, "error": error}));
            }
            settings.objects += 1;
            add_unread(&doc, &asset, &result.consumed, &mut fields);
        }
    }
    finish(&mut settings, fields);
    Ok(SettingsReports {
        importer_fields: imports,
        project_settings_fields: settings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_field_no_longer_consumed_is_reported_including_zero_values() {
        let doc =
            unbound_yaml::parse_documents("--- !u!4 &1\nTransform:\n  x: 0\n  nested:\n    y: 1\n")
                .unwrap()
                .remove(0);
        let mut fields = FieldTable::default();
        add_unread(
            &doc,
            "Assets/b.asset",
            &BTreeSet::from(["x".into(), "nested.y".into()]),
            &mut fields,
        );
        assert!(fields.is_empty());
        add_unread(
            &doc,
            "Assets/b.asset",
            &BTreeSet::from(["nested.y".into()]),
            &mut fields,
        );
        assert_eq!(fields.get(4, "Transform", "x").unwrap().count, 1);
        add_unread(&doc, "Assets/a.asset", &BTreeSet::new(), &mut fields);
        assert_eq!(fields.get(4, "Transform", "x").unwrap().count, 2);
        assert_eq!(
            fields.get(4, "Transform", "x").unwrap().example_asset,
            "Assets/a.asset"
        );
    }
    #[test]
    fn diagnostic_tree_encoding_does_not_count_as_a_reader() {
        let mut value = unbound_yaml::parse_value("unread: 0\nnested: {unread: 0}\n").unwrap();
        let reads = unbound_yaml::reads::FieldReads::default();
        reads.track(&mut value);
        let _ = serde_json::to_vec(&JsonNode(&value)).unwrap();
        let present = collect_paths(&value);
        assert_eq!(present.len(), 2);
        assert!(reads.paths().is_empty());
    }

    #[test]
    fn importer_and_settings_coverage_follows_the_reader_not_a_key_table() {
        for (name, yaml) in [
            (
                "Meta",
                "TextureImporter:\n  mipmaps:\n    enableMipMap: 0\n  ignoredOption: 0\n",
            ),
            ("PlayerSettings", "productName: Test\nignoredOption: 0\n"),
        ] {
            let original = unbound_yaml::parse_value(yaml).unwrap();
            let run = |consume: bool| {
                let mut value = original.clone();
                let reads = unbound_yaml::reads::FieldReads::default();
                reads.track(&mut value);
                if consume {
                    if name == "Meta" {
                        unbound_assets::meta::read_inputs(&value, "Android");
                    } else {
                        let _ = value.get("productName").and_then(Value::as_str);
                    }
                }
                let mut fields = FieldTable::default();
                let doc = Document {
                    class_id: 0,
                    file_id: 1,
                    stripped: false,
                    type_name: name.into(),
                    body: original.clone(),
                };
                add_unread(&doc, "input", &reads.consumed(&value), &mut fields);
                fields
                    .into_values()
                    .map(|field| field.path)
                    .collect::<BTreeSet<_>>()
            };
            let path = if name == "Meta" {
                "TextureImporter.mipmaps.enableMipMap"
            } else {
                "productName"
            };
            assert!(!run(true).contains(path));
            assert!(run(false).contains(path));
            assert!(run(true).iter().any(|p| p.ends_with("ignoredOption")));
        }
    }

    #[test]
    fn model_animation_inputs_use_the_same_decoder_as_the_importer() {
        let mut value = unbound_yaml::parse_value("ModelImporter:\n  animations:\n    animationCompression: 0\n    motionNodeName: Root\n    unread: 0\n").unwrap();
        let reads = unbound_yaml::reads::FieldReads::default();
        reads.track(&mut value);
        unbound_assets::meta::read_inputs(&value, "Standalone");
        assert!(
            reads
                .paths()
                .contains("ModelImporter.animations.animationCompression")
        );
        assert!(
            reads
                .paths()
                .contains("ModelImporter.animations.motionNodeName")
        );
        assert!(!reads.paths().contains("ModelImporter.animations.unread"));
    }

    #[test]
    fn retained_but_unapplied_import_options_still_may_change_behaviour() {
        let mut body = unbound_yaml::parse_value(
            "AudioImporter:\n  forceToMono: 1\n  defaultSettings:\n    quality: 0.25\n    sampleRateSetting: 1\n    compressionFormat: 1\n",
        )
        .unwrap();
        let original = body.clone();
        let reads = unbound_yaml::reads::FieldReads::default();
        reads.track(&mut body);
        let settings = unbound_assets::AudioSettings::read(&body, "Standalone");
        assert_eq!(settings.sample.quality, 0.25);
        assert_eq!(settings.sample.sample_rate_setting, 1);
        assert_eq!(settings.sample.compression_format, 1);
        let doc = Document {
            class_id: 0,
            file_id: 1,
            stripped: false,
            type_name: "Meta".into(),
            body: original,
        };
        let mut fields = FieldTable::default();
        add_unread(&doc, "sound.wav.meta", &reads.paths(), &mut fields);
        for path in [
            "AudioImporter.defaultSettings.sampleRateSetting",
            "AudioImporter.defaultSettings.compressionFormat",
        ] {
            assert!(
                fields
                    .values()
                    .any(|field| field.path == path && field.reason.is_none())
            );
        }
        assert!(fields.values().any(
            |field| field.path == "AudioImporter.defaultSettings.quality" && field.reason.is_none()
        ));
        assert!(
            !fields
                .values()
                .any(|field| field.path == "AudioImporter.forceToMono")
        );
    }

    #[test]
    fn json_project_settings_preserve_unread_array_and_literal_key_paths() {
        let root = unbound_project::cache_root()
            .join("doctor-tests")
            .join(format!("json-settings-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("PackageSettings.asset");
        std::fs::write(
            &path,
            concat!(
                "\u{feff}",
                r#"{"keys":["a"],"a.b":0,"nested":{"unused":false}}"#
            ),
        )
        .unwrap();
        let doc = read_settings_documents(&path, None).unwrap().remove(0);
        let mut fields = FieldTable::default();
        add_unread(
            &doc,
            "ProjectSettings/PackageSettings.asset",
            &BTreeSet::new(),
            &mut fields,
        );
        let paths: BTreeSet<_> = fields.values().map(|field| field.path.as_str()).collect();
        assert_eq!(paths, BTreeSet::from(["keys[]", "a\\.b", "nested.unused"]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recognizes_binary_headers_and_reports_unsupported_versions() {
        let root = unbound_project::cache_root()
            .join("doctor-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("future.asset");
        let mut bytes = [0u8; 48];
        bytes[8..12].copy_from_slice(&31u32.to_be_bytes());
        bytes[24..32].copy_from_slice(&48u64.to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        let error = read_documents(&path).unwrap().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported serialized file version 31")
        );
        let yaml = root.join("bom.asset");
        std::fs::write(
            &yaml,
            "\u{feff}%YAML 1.1\n--- !u!4 &1\nTransform:\n  m_RootOrder: 0\n",
        )
        .unwrap();
        assert_eq!(read_documents(&yaml).unwrap().unwrap().len(), 1);
        assert!(
            read_documents(&root.join("missing.asset"))
                .unwrap()
                .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_allow_list_entry_requires_a_specific_reason() {
        let mut seen = BTreeSet::new();
        for (path, why) in NO_RUNTIME_EFFECT.iter().chain(META_NO_RUNTIME_EFFECT) {
            assert!(!path.trim().is_empty() && !why.trim().is_empty());
            assert!(seen.insert(path));
        }
        assert!(reason("Meta", "m_Enabled").is_none());
        assert!(reason("Meta", "nested.serializedVersion").is_none());
    }

    #[test]
    fn literal_field_names_cannot_collide_with_nested_or_array_paths() {
        let doc = unbound_yaml::parse_documents(
            "--- !u!4 &1\nTransform:\n  a.b: 1\n  a:\n    b: 2\n  'items[]': 3\n  items: [4]\n",
        )
        .unwrap()
        .remove(0);
        let mut fields = FieldTable::default();
        add_unread(
            &doc,
            "Assets/a.asset",
            &BTreeSet::from(["a\\.b".into()]),
            &mut fields,
        );
        assert!(fields.get(4, "Transform", "a\\.b").is_none());
        for path in ["a.b", "items\\[\\]", "items[]"] {
            assert_eq!(fields.get(4, "Transform", path).unwrap().count, 1);
        }
    }

    #[test]
    fn large_sequence_collects_deduplicated_paths_and_merges_tables() {
        let scalars: Vec<Value> = (0..50_000).map(|i| Value::Scalar(i.to_string())).collect();
        let structs: Vec<Value> = (0..5_000)
            .map(|i| {
                Value::Map(
                    vec![
                        ("x".into(), Value::Scalar(i.to_string())),
                        ("a.b".into(), Value::Scalar("1".into())),
                    ]
                    .into(),
                )
            })
            .collect();
        let body = Value::Map(
            vec![
                ("weights".into(), Value::Seq(scalars)),
                ("entries".into(), Value::Seq(structs)),
            ]
            .into(),
        );
        let present = collect_paths(&body);
        assert_eq!(
            present,
            HashSet::from([
                "weights[]".to_string(),
                "entries[].x".to_string(),
                "entries[].a\\.b".to_string(),
            ])
        );
        let consumed = HashSet::from(["weights".to_string(), "entries[].x".to_string()]);
        let mut first = FieldTable::default();
        add_unread_paths(
            114,
            "MonoBehaviour",
            "Assets/z.asset",
            &present,
            &consumed,
            &mut first,
        );
        let mut second = FieldTable::default();
        add_unread_paths(
            114,
            "MonoBehaviour",
            "Assets/a.asset",
            &present,
            &consumed,
            &mut second,
        );
        first.merge(second);
        assert!(first.get(114, "MonoBehaviour", "weights[]").is_none());
        assert!(first.get(114, "MonoBehaviour", "entries[].x").is_none());
        let unread = first.get(114, "MonoBehaviour", "entries[].a\\.b").unwrap();
        assert_eq!(unread.count, 2);
        assert_eq!(unread.example_asset, "Assets/a.asset");
    }

    #[test]
    fn read_serialized_file_classifies_headers_in_one_open() {
        let root = unbound_project::cache_root()
            .join("doctor-tests")
            .join(format!("classify-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();

        let yaml = root.join("scene.unity");
        std::fs::write(&yaml, "%YAML 1.1\n--- !u!1 &1\nGameObject:\n").unwrap();
        assert_eq!(
            read_serialized_file(&yaml).unwrap().unwrap().0,
            SerializedKind::Yaml
        );

        let bom = root.join("bom.asset");
        std::fs::write(&bom, "\u{feff}%YAML 1.1\n--- !u!4 &1\nTransform:\n").unwrap();
        assert_eq!(
            read_serialized_file(&bom).unwrap().unwrap().0,
            SerializedKind::Yaml
        );

        let bundle = root.join("pack.bundle");
        std::fs::write(&bundle, b"UnityFS\0payload").unwrap();
        assert_eq!(
            read_serialized_file(&bundle).unwrap().unwrap().0,
            SerializedKind::Bundle
        );

        let plain = root.join("notes.txt");
        std::fs::write(&plain, "not a serialized unity file").unwrap();
        assert!(read_serialized_file(&plain).is_none());

        assert!(
            read_serialized_file(&root.join("missing.asset"))
                .unwrap()
                .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
