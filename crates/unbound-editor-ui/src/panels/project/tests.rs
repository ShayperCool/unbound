use super::{
    OneColFlatRow, ProjectAction, ProjectDisplayItem, build_project_display_items,
    navigation::{
        breadcrumb_parents, navigate_project_items_arrow, navigate_project_one_col_arrow,
        navigate_project_sidebar_arrow,
    },
    one_column::build_one_column_index,
    search::{ParsedSearchQuery, collect_visible_assets},
    two_column::{ProjectDisplayList, sidebar_indent},
};
use crate::state::{AssetEntry, EditorState, ProjectSearchScope, SubAssetEntry};
use crate::theme::ThemePreset;
use std::collections::{BTreeMap, HashSet};

fn make_entry(path: &str, asset_type: &str, is_folder: bool) -> AssetEntry {
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    let parent_folder = path
        .rsplit_once('/')
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    let short_type = if is_folder {
        "Folder".into()
    } else {
        asset_type.rsplit('.').next().unwrap_or(asset_type).into()
    };
    AssetEntry {
        path: path.to_string(),
        name,
        guid: String::new(),
        asset_type: asset_type.to_string(),
        short_type,
        is_folder,
        has_sub_assets: false,
        parent_folder,
        labels: Vec::new(),
    }
}

fn build_folder_tree(assets: &[AssetEntry]) -> BTreeMap<String, Vec<String>> {
    let mut children: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
    children.entry("Assets".into()).or_default();
    for a in assets {
        let folder = if a.is_folder {
            a.path.as_str()
        } else {
            a.parent_folder.as_str()
        };
        if folder.is_empty() {
            continue;
        }
        let mut cur = folder;
        loop {
            children.entry(cur.to_string()).or_default();
            if let Some((parent, _)) = cur.rsplit_once('/') {
                children
                    .entry(parent.to_string())
                    .or_default()
                    .insert(cur.to_string());
                cur = parent;
            } else {
                break;
            }
        }
    }
    children
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

#[test]
fn project_navigation_preserves_paths_and_aligns_root_children() {
    assert_eq!(
        breadcrumb_parents("Assets/Art/Тест/Art").collect::<Vec<_>>(),
        [
            ("Assets", "Assets"),
            ("Art", "Assets/Art"),
            ("Тест", "Assets/Art/Тест"),
            ("Art", "Assets/Art/Тест/Art")
        ]
    );
    assert_eq!(breadcrumb_parents("").count(), 0);
    assert_eq!(sidebar_indent(0), sidebar_indent(1));
    assert_eq!(sidebar_indent(2) - sidebar_indent(1), 12.);
}

#[test]
fn search_does_not_slice_through_unicode_names() {
    let query = ParsedSearchQuery::parse("雪 xя 🎥 T:Camera L:Props");
    assert_eq!(query.name_tokens, ["雪", "xя", "🎥"]);
    assert_eq!(query.type_tokens, ["camera"]);
    assert_eq!(query.label_tokens, ["props"]);
}

#[test]
fn search_matches_only_leaf_name_not_ancestor_folders() {
    let mut state = EditorState::new(ThemePreset::Noir);
    state.assets = vec![
        make_entry(
            "Assets/ExampleGame/Animation",
            "UnityEditor.DefaultAsset",
            true,
        ),
        make_entry("Assets/ExampleGame/Art", "UnityEditor.DefaultAsset", true),
        make_entry(
            "Assets/ExampleGame/Audio/Footstep.wav",
            "UnityEngine.AudioClip",
            false,
        ),
        make_entry(
            "Assets/ExampleGame/Scripts/GameEnding.cs",
            "UnityEditor.MonoScript",
            false,
        ),
        make_entry(
            "Assets/ExampleGame/Scenes/DemoScene.unity",
            "UnityEditor.SceneAsset",
            false,
        ),
    ];
    let tree = build_folder_tree(&state.assets);
    state.project_search = "Game".into();

    let results = collect_visible_assets(&state, &tree);
    let paths: Vec<&str> = results.iter().map(|a| a.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "Assets/ExampleGame",
            "Assets/ExampleGame/Scripts/GameEnding.cs"
        ]
    );
}

#[test]
fn search_supports_type_tokens_and_combined_filters() {
    let mut state = EditorState::new(ThemePreset::Noir);
    state.assets = vec![
        make_entry(
            "Assets/Demo/DemoScene.unity",
            "UnityEditor.SceneAsset",
            false,
        ),
        make_entry(
            "Assets/Demo/MainScene.unity",
            "UnityEditor.SceneAsset",
            false,
        ),
        make_entry(
            "Assets/Demo/DemoHero.prefab",
            "UnityEngine.GameObject",
            false,
        ),
        make_entry("Assets/Demo/DemoMat.mat", "UnityEngine.Material", false),
        make_entry("Assets/Demo/DemoScript.cs", "UnityEditor.MonoScript", false),
        make_entry("Assets/Demo/DemoTex.png", "UnityEngine.Texture2D", false),
        make_entry("Assets/Demo/DemoShader.shader", "UnityEngine.Shader", false),
        make_entry("Assets/Demo/DemoClip.wav", "UnityEngine.AudioClip", false),
        make_entry("Assets/Demo/DemoModel.fbx", "UnityEngine.Mesh", false),
        make_entry(
            "Assets/Demo/DemoAnim.anim",
            "UnityEngine.AnimationClip",
            false,
        ),
        make_entry(
            "Assets/Demo/DemoCtrl.controller",
            "UnityEditor.Animations.AnimatorController",
            false,
        ),
        make_entry("Assets/Demo/DemoFont.ttf", "UnityEngine.Font", false),
        make_entry(
            "Assets/Demo/DemoData.asset",
            "UnityEngine.ScriptableObject",
            false,
        ),
    ];
    let tree = build_folder_tree(&state.assets);

    // Combined type + name token
    state.project_search = "t:Scene Demo".into();
    let res = collect_visible_assets(&state, &tree);
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].path, "Assets/Demo/DemoScene.unity");

    // Multiple t: tokens OR together, AND with leaf name token
    state.project_search = "t:Scene t:Prefab Demo".into();
    let res = collect_visible_assets(&state, &tree);
    let paths: Vec<&str> = res.iter().map(|a| a.path.as_str()).collect();
    assert_eq!(
        paths,
        vec!["Assets/Demo/DemoHero.prefab", "Assets/Demo/DemoScene.unity"]
    );

    // t:Folder finds folders only
    state.project_search = "t:Folder".into();
    let res = collect_visible_assets(&state, &tree);
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].path, "Assets/Demo");

    // All documented aliases match accurately
    for (query, expected) in [
        ("t:MonoScript", "Assets/Demo/DemoScript.cs"),
        ("t:Texture2D", "Assets/Demo/DemoTex.png"),
        ("t:Sprite", "Assets/Demo/DemoTex.png"),
        ("t:AudioClip", "Assets/Demo/DemoClip.wav"),
        ("t:Shader", "Assets/Demo/DemoShader.shader"),
        ("t:Model", "Assets/Demo/DemoModel.fbx"),
        ("t:AnimationClip", "Assets/Demo/DemoAnim.anim"),
        ("t:AnimatorController", "Assets/Demo/DemoCtrl.controller"),
        ("t:Font", "Assets/Demo/DemoFont.ttf"),
        ("t:ScriptableObject", "Assets/Demo/DemoData.asset"),
    ] {
        state.project_search = query.into();
        let res = collect_visible_assets(&state, &tree);
        assert_eq!(res.len(), 1, "query {query}");
        assert_eq!(res[0].path, expected, "query {query}");
    }
}

#[test]
fn search_respects_all_four_scopes() {
    let mut state = EditorState::new(ThemePreset::Noir);
    state.assets = vec![
        make_entry("Assets/SubA/Hero.prefab", "UnityEngine.GameObject", false),
        make_entry(
            "Assets/SubB/HeroAlt.prefab",
            "UnityEngine.GameObject",
            false,
        ),
        make_entry(
            "Packages/com.foo/HeroPkg.prefab",
            "UnityEngine.GameObject",
            false,
        ),
    ];
    let tree = build_folder_tree(&state.assets);
    state.project_current_folder = "Assets/SubA".into();
    state.project_search = "Hero".into();

    state.project_search_scope = ProjectSearchScope::All;
    assert_eq!(collect_visible_assets(&state, &tree).len(), 3);

    state.project_search_scope = ProjectSearchScope::Assets;
    assert_eq!(collect_visible_assets(&state, &tree).len(), 2);

    state.project_search_scope = ProjectSearchScope::Packages;
    let pkg = collect_visible_assets(&state, &tree);
    assert_eq!(pkg.len(), 1);
    assert_eq!(pkg[0].path, "Packages/com.foo/HeroPkg.prefab");

    state.project_search_scope = ProjectSearchScope::CurrentFolder;
    let cur = collect_visible_assets(&state, &tree);
    assert_eq!(cur.len(), 1);
    assert_eq!(cur[0].path, "Assets/SubA/Hero.prefab");
}

#[test]
fn large_project_one_column_cache_avoids_rebuilds_and_lookup_is_indexed() {
    let mut state = EditorState::new(crate::theme::ThemePreset::Noir);
    let mut assets = Vec::with_capacity(2500);
    for d in 0..25 {
        let folder = format!("Assets/Zone_{d:02}");
        assets.push(make_entry(&folder, "DefaultAsset", true));
        for f in 0..99 {
            assets.push(make_entry(
                &format!("{folder}/Asset_{f:03}.prefab"),
                "UnityEngine.GameObject",
                false,
            ));
        }
    }
    state.assets = assets;
    state.rebuild_asset_index();
    state.project_folder_children = build_folder_tree(&state.assets);
    state.assets_cache_version = 1;
    state.project_expanded_folders.insert("Assets".into());
    for d in 0..25 {
        state
            .project_expanded_folders
            .insert(format!("Assets/Zone_{d:02}"));
    }
    state.project_expanded_version = 1;

    let index = build_one_column_index(&state.assets, &state.project_folder_children);
    for _ in 0..5 {
        state.project_one_col_cache.ensure_fresh(
            &index,
            &state.project_folder_children,
            &state.assets,
            state.assets_cache_version,
            &state.project_expanded_folders,
            state.project_expanded_version,
        );
    }
    // Assets root + 25 zone folders + 25*99 files = 2501 rows, rebuilt once.
    assert_eq!(state.project_one_col_cache.rebuild_count, 1);
    assert_eq!(state.project_one_col_cache.rows.len(), 2501);

    // Collapsing one folder bumps expanded_version and shrinks visible row count cleanly.
    state.project_expanded_folders.remove("Assets/Zone_00");
    state.project_expanded_version += 1;
    state.project_one_col_cache.ensure_fresh(
        &index,
        &state.project_folder_children,
        &state.assets,
        state.assets_cache_version,
        &state.project_expanded_folders,
        state.project_expanded_version,
    );
    assert_eq!(state.project_one_col_cache.rebuild_count, 2);
    assert_eq!(state.project_one_col_cache.rows.len(), 2501 - 99);

    // O(1) indexed asset lookup matches exact asset entry.
    let found = state
        .find_asset_by_path("Assets/Zone_24/Asset_098.prefab")
        .expect("indexed lookup");
    assert_eq!(found.name, "Asset_098.prefab");
    assert!(
        state
            .find_asset_by_path("Assets/DoesNotExist.mat")
            .is_none()
    );
}

#[test]
fn sub_asset_expansion_inlines_children_and_drag_drop_payload_matches_object_fields() {
    let mut sheet = make_entry(
        "Assets/Sprites/HeroSheet.png",
        "UnityEngine.Texture2D",
        false,
    );
    sheet.has_sub_assets = true;
    let mat = make_entry("Assets/Materials/Body.mat", "UnityEngine.Material", false);
    let entries = vec![sheet, mat];

    let mut expanded = HashSet::new();
    let mut sub_map = std::collections::HashMap::new();
    let sprite_a = SubAssetEntry {
        name: "Hero_Idle_0".into(),
        type_name: "UnityEngine.Sprite".into(),
        short_type: "Sprite".into(),
        instance_id: 101,
        local_file_id: 21300000,
        object_id: "obj:1:101".into(),
        asset_path: "Assets/Sprites/HeroSheet.png".into(),
    };
    let sprite_b = SubAssetEntry {
        name: "Hero_Idle_1".into(),
        type_name: "UnityEngine.Sprite".into(),
        short_type: "Sprite".into(),
        instance_id: 102,
        local_file_id: 21300002,
        object_id: "obj:1:102".into(),
        asset_path: "Assets/Sprites/HeroSheet.png".into(),
    };
    sub_map.insert(
        "Assets/Sprites/HeroSheet.png".to_string(),
        vec![sprite_a.clone(), sprite_b],
    );

    // Collapsed: only the 2 main assets appear.
    let collapsed = build_project_display_items(&entries, &expanded, &sub_map);
    assert_eq!(collapsed.len(), 2);

    // Expanded: HeroSheet.png is followed immediately by its 2 Sprite sub-assets, then Body.mat.
    expanded.insert("Assets/Sprites/HeroSheet.png".to_string());
    let expanded_items = build_project_display_items(&entries, &expanded, &sub_map);
    assert_eq!(expanded_items.len(), 4);
    assert!(matches!(expanded_items[0], ProjectDisplayItem::Main(e) if e.name == "HeroSheet.png"));
    assert!(
        matches!(expanded_items[1], ProjectDisplayItem::SubAsset(s) if s.name == "Hero_Idle_0")
    );
    assert!(
        matches!(expanded_items[2], ProjectDisplayItem::SubAsset(s) if s.name == "Hero_Idle_1")
    );
    assert!(matches!(expanded_items[3], ProjectDisplayItem::Main(e) if e.name == "Body.mat"));

    // Sub-asset drag payload matches Sprite ObjectFields and rejects mismatched types.
    let payload = crate::panels::property_drawers::InspectorDragPayload::ProjectSubAsset {
        object_id: sprite_a.object_id.clone(),
        path: sprite_a.asset_path.clone(),
        name: sprite_a.name.clone(),
        asset_type: sprite_a.type_name.clone(),
        short_type: sprite_a.short_type.clone(),
    };
    assert!(
        crate::panels::property_drawers::is_drag_compatible_with_object_field(&payload, "Sprite")
    );
    assert!(
        crate::panels::property_drawers::is_drag_compatible_with_object_field(&payload, "Object")
    );
    assert!(
        !crate::panels::property_drawers::is_drag_compatible_with_object_field(
            &payload, "Material"
        )
    );
}

#[test]
fn project_browser_arrow_navigation_supports_one_col_sidebar_and_grid() {
    // 1. One-Column tree: Up/Down/Right expand/Left collapse/parent jump
    let rows = vec![
        OneColFlatRow::Folder {
            path: "Assets".into(),
            depth: 0,
            has_children: true,
            is_expanded: true,
        },
        OneColFlatRow::Folder {
            path: "Assets/Scripts".into(),
            depth: 1,
            has_children: true,
            is_expanded: false,
        },
        OneColFlatRow::File {
            entry: make_entry("Assets/Main.unity", "UnityEditor.SceneAsset", false),
            depth: 1,
        },
    ];
    // Down from Assets -> selects Assets/Scripts
    assert!(matches!(
        navigate_project_one_col_arrow(&rows, Some("Assets"), true, false, false, false, false),
        Some(ProjectAction::SelectAsset { ref path, .. }) if path == "Assets/Scripts"
    ));
    // Right on collapsed Assets/Scripts -> expands it
    assert!(matches!(
        navigate_project_one_col_arrow(
            &rows,
            Some("Assets/Scripts"),
            false,
            false,
            true,
            false,
            false
        ),
        Some(ProjectAction::ToggleFolderExpand(ref p)) if p == "Assets/Scripts"
    ));
    // Left on Assets/Main.unity -> selects parent Assets
    assert!(matches!(
        navigate_project_one_col_arrow(
            &rows,
            Some("Assets/Main.unity"),
            false,
            false,
            false,
            true,
            false
        ),
        Some(ProjectAction::SelectAsset { ref path, .. }) if path == "Assets"
    ));
    // Left on expanded Assets -> collapses it
    assert!(matches!(
        navigate_project_one_col_arrow(&rows, Some("Assets"), false, false, false, true, false),
        Some(ProjectAction::ToggleFolderExpand(ref p)) if p == "Assets"
    ));

    // 2. Two-Column grid navigation (3 columns, 5 items)
    let entries = vec![
        make_entry("Assets/A.mat", "UnityEngine.Material", false),
        make_entry("Assets/B.mat", "UnityEngine.Material", false),
        make_entry("Assets/C.mat", "UnityEngine.Material", false),
        make_entry("Assets/D.mat", "UnityEngine.Material", false),
        make_entry("Assets/E.mat", "UnityEngine.Material", false),
    ];
    let expanded = HashSet::new();
    let subs = std::collections::HashMap::new();
    let list = ProjectDisplayList::from_entries(&entries, &expanded, &subs);
    // Right from A -> B
    assert!(matches!(
        navigate_project_items_arrow(
            &list,
            3,
            Some("Assets/A.mat"),
            None,
            &expanded,
            false,
            false,
            false,
            true,
            false,
            false
        ),
        Some(ProjectAction::SelectAsset { ref path, .. }) if path == "Assets/B.mat"
    ));
    // Down from B (idx 1) with 3 cols -> E (idx 4)
    assert!(matches!(
        navigate_project_items_arrow(
            &list,
            3,
            Some("Assets/B.mat"),
            None,
            &expanded,
            false,
            true,
            false,
            false,
            false,
            false
        ),
        Some(ProjectAction::SelectAsset { ref path, .. }) if path == "Assets/E.mat"
    ));
    // Up from E (idx 4) with 3 cols -> B (idx 1)
    assert!(matches!(
        navigate_project_items_arrow(
            &list,
            3,
            Some("Assets/E.mat"),
            None,
            &expanded,
            false,
            false,
            true,
            false,
            false,
            false
        ),
        Some(ProjectAction::SelectAsset { ref path, .. }) if path == "Assets/B.mat"
    ));

    // 3. Two-Column sidebar folder navigation
    let mut fc: BTreeMap<String, Vec<String>> = BTreeMap::new();
    fc.insert(
        "Assets".into(),
        vec!["Assets/Art".into(), "Assets/Code".into()],
    );
    fc.insert("Assets/Art".into(), vec!["Assets/Art/Textures".into()]);
    fc.insert("Assets/Code".into(), Vec::new());
    let mut exp_folders = HashSet::new();
    exp_folders.insert("Assets".into());
    assert!(matches!(
        navigate_project_sidebar_arrow(&fc, &entries, &exp_folders, "Assets", true, false, false, false),
        Some(ProjectAction::NavigateFolder(ref p)) if p == "Assets/Art"
    ));
    assert!(matches!(
        navigate_project_sidebar_arrow(&fc, &entries, &exp_folders, "Assets/Art", false, false, true, false),
        Some(ProjectAction::ToggleFolderExpand(ref p)) if p == "Assets/Art"
    ));
    assert!(matches!(
        navigate_project_sidebar_arrow(&fc, &entries, &exp_folders, "Assets/Code", false, false, false, true),
        Some(ProjectAction::NavigateFolder(ref p)) if p == "Assets"
    ));
}
