//! `TypeCache`-backed anchored `Add Component` popover with categorized tree drill-down,
//! fuzzy search ranking, and keyboard navigation.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    state::{ComponentCatalogItem, EditorState},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, Margin, RichText, Sense, Stroke, Ui, pos2};
use std::collections::BTreeMap;

use super::component_icon;

/// Fallback catalog used only before the first `ComponentCatalogGet` response arrives.
const FALLBACK_COMPONENT_CATALOG: &[(&str, &[&str])] = &[
    (
        "Physics",
        &[
            "Rigidbody",
            "BoxCollider",
            "SphereCollider",
            "CapsuleCollider",
            "MeshCollider",
            "CharacterController",
        ],
    ),
    (
        "Rendering",
        &[
            "MeshFilter",
            "MeshRenderer",
            "SkinnedMeshRenderer",
            "Camera",
            "Light",
            "SpriteRenderer",
            "LineRenderer",
            "TrailRenderer",
        ],
    ),
    ("Audio", &["AudioSource", "AudioListener"]),
    (
        "UI",
        &[
            "Canvas",
            "CanvasScaler",
            "GraphicRaycaster",
            "Image",
            "RawImage",
            "Text",
            "Button",
        ],
    ),
    ("Effects", &["ParticleSystem", "Animator", "Animation"]),
    ("Navigation", &["NavMeshAgent", "NavMeshObstacle"]),
];

/// Fuzzy match score for the `Add Component` popup (higher = better match, `None` = no match).
/// Ranks exact match > prefix > camelCase initials > substring > ordered fuzzy subsequence.
pub fn fuzzy_score_component(query: &str, item: &ComponentCatalogItem) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let name_l = item.display_name.to_ascii_lowercase();
    let type_l = item.type_name.to_ascii_lowercase();
    let path_l = item.menu_path.to_ascii_lowercase();

    if name_l == q || type_l == q {
        return Some(10_000 - item.display_name.len() as i32);
    }
    if name_l.starts_with(&q) || type_l.starts_with(&q) {
        return Some(8_000 - item.display_name.len() as i32);
    }

    // CamelCase / word-boundary initials match (e.g. "bc" -> "BoxCollider", "mr" -> "MeshRenderer")
    let mut prev_char: Option<char> = None;
    let initials: String = item
        .display_name
        .chars()
        .filter(|&ch| {
            let keep = prev_char.is_none()
                || ch.is_uppercase()
                || matches!(prev_char, Some(' ' | '_' | '/'));
            prev_char = Some(ch);
            keep
        })
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if !initials.is_empty() && initials.starts_with(&q) {
        return Some(7_000 - item.display_name.len() as i32);
    }

    if let Some(pos) = name_l.find(&q) {
        return Some(5_000 - (pos as i32) * 10 - item.display_name.len() as i32);
    }
    if let Some(pos) = type_l.find(&q) {
        return Some(4_500 - (pos as i32) * 10 - item.type_name.len() as i32);
    }
    if let Some(pos) = path_l.find(&q) {
        return Some(3_000 - (pos as i32) * 5 - item.menu_path.len() as i32);
    }

    // Ordered fuzzy subsequence match on display_name
    let mut q_chars = q.chars().peekable();
    let mut consecutive = 0i32;
    let mut score = 1_000i32;
    for (idx, ch) in name_l.chars().enumerate() {
        if q_chars.peek() == Some(&ch) {
            q_chars.next();
            consecutive += 1;
            score += 20 + consecutive * 15 - (idx as i32);
        } else {
            consecutive = 0;
        }
    }
    if q_chars.peek().is_none() {
        return Some(score.max(1));
    }
    None
}

/// Applies keyboard `Up`/`Down`/`Enter`/`Escape` navigation to an item list of length `count`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKeyAction {
    None,
    Select(usize),
    Close,
}

pub fn step_popup_keyboard_nav(
    selected_idx: &mut usize,
    count: usize,
    up: bool,
    down: bool,
    enter: bool,
    escape: bool,
) -> PopupKeyAction {
    if escape {
        return PopupKeyAction::Close;
    }
    if count == 0 {
        *selected_idx = 0;
        return PopupKeyAction::None;
    }
    if *selected_idx >= count {
        *selected_idx = count - 1;
    }
    if down {
        *selected_idx = (*selected_idx + 1) % count;
    }
    if up {
        *selected_idx = if *selected_idx == 0 {
            count - 1
        } else {
            *selected_idx - 1
        };
    }
    if enter {
        return PopupKeyAction::Select(*selected_idx);
    }
    PopupKeyAction::None
}

fn build_effective_catalog(state: &EditorState) -> Vec<ComponentCatalogItem> {
    if !state.component_catalog.is_empty() {
        return state.component_catalog.clone();
    }
    let mut out = Vec::new();
    for &(cat, items) in FALLBACK_COMPONENT_CATALOG {
        for &name in items {
            out.push(ComponentCatalogItem {
                menu_path: format!("{cat}/{name}"),
                category: cat.to_string(),
                display_name: name.to_string(),
                type_name: name.to_string(),
                full_name: format!("UnityEngine.{name}"),
                is_script: false,
                order: 0,
            });
        }
    }
    for a in &state.assets {
        if !a.is_folder
            && let Some(stem) = a
                .name
                .strip_suffix(".cs")
                .or_else(|| a.name.strip_suffix(".CS"))
        {
            out.push(ComponentCatalogItem {
                menu_path: format!("Scripts/{stem}"),
                category: "Scripts".into(),
                display_name: stem.to_string(),
                type_name: stem.to_string(),
                full_name: stem.to_string(),
                is_script: true,
                order: 0,
            });
        }
    }
    out
}

/// Anchored Unity-style `Add Component` popover backed by `TypeCache` (`ComponentCatalogGet`)
/// with categorized tree drill-down, fuzzy search ranking, and arrow/Enter/Esc keyboard nav.
pub(super) fn show_add_component_popup(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    all_go_ids: &[String],
) {
    let catalog = build_effective_catalog(state);
    let popup_w = 270.0;
    let popup_h = 340.0;
    let screen = ui.ctx().content_rect();
    let anchor = state.add_component_anchor.unwrap_or_else(|| {
        pos2(
            screen.center().x - popup_w * 0.5,
            screen.center().y - popup_h * 0.5,
        )
    });
    let pos = pos2(
        anchor.x.clamp(
            screen.left() + 8.0,
            (screen.right() - popup_w - 8.0).max(8.0),
        ),
        anchor.y.clamp(
            screen.top() + 8.0,
            (screen.bottom() - popup_h - 8.0).max(8.0),
        ),
    );

    let mut chosen_type: Option<String> = None;
    let mut close_popup = false;

    let area_resp = egui::Area::new(egui::Id::NULL.with("unbound_add_component_anchored"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(theme.elevated)
                .stroke(Stroke::new(1.0, theme.border_strong))
                .corner_radius(theme.small_radius())
                .shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 14,
                    spread: 0,
                    color: Color32::from_black_alpha(120),
                })
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(popup_w - 16.0);
                    ui.set_max_width(popup_w - 16.0);
                    ui.set_max_height(popup_h);

                    let search_id = egui::Id::NULL.with("add_comp_search_input");
                    let search_resp = widgets::search_input(
                        ui,
                        theme,
                        &mut state.add_component_search,
                        "Search components...",
                        search_id,
                    );
                    if search_resp.changed() {
                        state.add_component_selected_idx = 0;
                    }
                    if !search_resp.has_focus() && state.add_component_search.is_empty() {
                        search_resp.request_focus();
                    }

                    ui.add_space(5.0);

                    let (key_up, key_down, key_enter, key_esc) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::ArrowUp),
                            i.key_pressed(egui::Key::ArrowDown),
                            i.key_pressed(egui::Key::Enter),
                            i.key_pressed(egui::Key::Escape),
                        )
                    });

                    let query = state.add_component_search.trim().to_string();

                    if !query.is_empty() {
                        // Fuzzy ranked flat list across entire TypeCache catalog
                        let mut scored: Vec<(i32, &ComponentCatalogItem)> = catalog
                            .iter()
                            .filter_map(|item| {
                                fuzzy_score_component(&query, item).map(|s| (s, item))
                            })
                            .collect();
                        scored.sort_by(|a, b| {
                            b.0.cmp(&a.0)
                                .then_with(|| a.1.display_name.cmp(&b.1.display_name))
                        });
                        scored.truncate(80);

                        match step_popup_keyboard_nav(
                            &mut state.add_component_selected_idx,
                            scored.len(),
                            key_up,
                            key_down,
                            key_enter,
                            key_esc,
                        ) {
                            PopupKeyAction::Close => close_popup = true,
                            PopupKeyAction::Select(idx) => {
                                if let Some((_, item)) = scored.get(idx) {
                                    chosen_type = Some(item.full_name.clone());
                                }
                            }
                            PopupKeyAction::None => {}
                        }

                        egui::ScrollArea::vertical()
                            .id_salt("add_comp_fuzzy_scroll")
                            .max_height(popup_h - 72.0)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for (idx, (_, item)) in scored.iter().enumerate() {
                                    let is_sel = idx == state.add_component_selected_idx;
                                    let (ico, col) = if item.is_script {
                                        (IconKind::Script, theme.sem_ok)
                                    } else {
                                        component_icon(&item.type_name, theme)
                                    };
                                    let row = egui::Frame::NONE
                                        .fill(if is_sel {
                                            theme.selected_strong
                                        } else {
                                            Color32::TRANSPARENT
                                        })
                                        .corner_radius(theme.small_radius())
                                        .inner_margin(Margin::symmetric(6, 4))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                widgets::icon_widget(ui, 13.0, ico, col);
                                                ui.label(
                                                    RichText::new(&item.display_name)
                                                        .size(11.5)
                                                        .color(theme.text),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(&item.category)
                                                                .size(9.5)
                                                                .color(theme.text_3),
                                                        );
                                                    },
                                                );
                                            });
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if row.hovered() {
                                        state.add_component_selected_idx = idx;
                                    }
                                    if row.clicked() {
                                        chosen_type = Some(item.full_name.clone());
                                    }
                                }
                                if scored.is_empty() {
                                    ui.add_space(4.0);
                                    if ui.button(format!("Add \"{query}\" by type name")).clicked()
                                    {
                                        chosen_type = Some(query.clone());
                                    }
                                }
                            });
                    } else {
                        // Categorized drill-down tree (Unity Component menu style)
                        let current_prefix = state.add_component_category_stack.join("/");
                        ui.horizontal(|ui| {
                            if !state.add_component_category_stack.is_empty() {
                                if ui.small_button("<").clicked() {
                                    state.add_component_category_stack.pop();
                                    state.add_component_selected_idx = 0;
                                }
                                ui.label(
                                    RichText::new(
                                        state
                                            .add_component_category_stack
                                            .last()
                                            .map(String::as_str)
                                            .unwrap_or("Component"),
                                    )
                                    .size(11.5)
                                    .strong()
                                    .color(theme.text),
                                );
                            } else {
                                ui.label(
                                    RichText::new("Component")
                                        .size(11.5)
                                        .strong()
                                        .color(theme.text),
                                );
                            }
                        });
                        ui.separator();

                        enum TreeEntry<'a> {
                            Category(String, usize),
                            Leaf(&'a ComponentCatalogItem),
                        }

                        let mut subcats: BTreeMap<String, usize> = BTreeMap::new();
                        let mut leaves: Vec<&ComponentCatalogItem> = Vec::new();
                        for item in &catalog {
                            let rest = if current_prefix.is_empty() {
                                Some(item.menu_path.as_str())
                            } else {
                                item.menu_path
                                    .strip_prefix(&current_prefix)
                                    .and_then(|r| r.strip_prefix('/'))
                            };
                            let Some(rest) = rest else {
                                continue;
                            };
                            if let Some((head, _)) = rest.split_once('/') {
                                *subcats.entry(head.to_string()).or_insert(0) += 1;
                            } else {
                                leaves.push(item);
                            }
                        }

                        let mut entries: Vec<TreeEntry<'_>> =
                            Vec::with_capacity(subcats.len() + leaves.len());
                        for (cat, count) in subcats {
                            entries.push(TreeEntry::Category(cat, count));
                        }
                        for leaf in leaves {
                            entries.push(TreeEntry::Leaf(leaf));
                        }

                        let mut push_cat: Option<String> = None;
                        match step_popup_keyboard_nav(
                            &mut state.add_component_selected_idx,
                            entries.len(),
                            key_up,
                            key_down,
                            key_enter,
                            key_esc,
                        ) {
                            PopupKeyAction::Close => {
                                if !state.add_component_category_stack.is_empty() {
                                    state.add_component_category_stack.pop();
                                    state.add_component_selected_idx = 0;
                                } else {
                                    close_popup = true;
                                }
                            }
                            PopupKeyAction::Select(idx) => {
                                if let Some(entry) = entries.get(idx) {
                                    match entry {
                                        TreeEntry::Category(cat, _) => {
                                            push_cat = Some(cat.clone());
                                        }
                                        TreeEntry::Leaf(item) => {
                                            chosen_type = Some(item.full_name.clone());
                                        }
                                    }
                                }
                            }
                            PopupKeyAction::None => {}
                        }

                        egui::ScrollArea::vertical()
                            .id_salt(("add_comp_tree_scroll", &current_prefix))
                            .max_height(popup_h - 92.0)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for (idx, entry) in entries.iter().enumerate() {
                                    let is_sel = idx == state.add_component_selected_idx;
                                    let row = egui::Frame::NONE
                                        .fill(if is_sel {
                                            theme.selected_strong
                                        } else {
                                            Color32::TRANSPARENT
                                        })
                                        .corner_radius(theme.small_radius())
                                        .inner_margin(Margin::symmetric(6, 4))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| match entry {
                                                TreeEntry::Category(cat, count) => {
                                                    widgets::icon_widget(
                                                        ui,
                                                        12.0,
                                                        IconKind::Folder,
                                                        theme.text_2,
                                                    );
                                                    ui.label(
                                                        RichText::new(cat)
                                                            .size(11.5)
                                                            .color(theme.text),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            widgets::icon_widget(
                                                                ui,
                                                                11.0,
                                                                IconKind::ChevronRight,
                                                                theme.text_3,
                                                            );
                                                            ui.label(
                                                                RichText::new(format!("{count}"))
                                                                    .size(9.5)
                                                                    .color(theme.text_3),
                                                            );
                                                        },
                                                    );
                                                }
                                                TreeEntry::Leaf(item) => {
                                                    let (ico, col) = if item.is_script {
                                                        (IconKind::Script, theme.sem_ok)
                                                    } else {
                                                        component_icon(&item.type_name, theme)
                                                    };
                                                    widgets::icon_widget(ui, 13.0, ico, col);
                                                    ui.label(
                                                        RichText::new(&item.display_name)
                                                            .size(11.5)
                                                            .color(theme.text),
                                                    );
                                                }
                                            });
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if row.hovered() {
                                        state.add_component_selected_idx = idx;
                                    }
                                    if row.clicked() {
                                        match entry {
                                            TreeEntry::Category(cat, _) => {
                                                push_cat = Some(cat.clone());
                                            }
                                            TreeEntry::Leaf(item) => {
                                                chosen_type = Some(item.full_name.clone());
                                            }
                                        }
                                    }
                                }
                            });

                        if let Some(cat) = push_cat {
                            state.add_component_category_stack.push(cat);
                            state.add_component_selected_idx = 0;
                        }
                    }
                });
        });

    // Close when clicking outside the anchored popover (and outside the toggle button itself
    // so clicking "Add Component" cleanly toggles the popup closed on click release).
    if ui.input(|i| i.pointer.any_pressed())
        && let Some(ptr) = ui.input(|i| i.pointer.interact_pos())
        && !area_resp.response.rect.contains(ptr)
        && !state
            .add_component_btn_rect
            .is_some_and(|r| r.contains(ptr))
    {
        close_popup = true;
    }

    if let Some(comp_type) = chosen_type {
        let short_label = comp_type
            .rsplit('.')
            .next()
            .unwrap_or(&comp_type)
            .to_string();
        if all_go_ids.len() > 1 {
            bridge.send_command(
                NativeGuiCommand::MultiComponentAdd {
                    game_object_ids: all_go_ids.to_vec(),
                    type_name: comp_type,
                },
                format!("Add {short_label}"),
                RefreshFlags::new(true, true, false),
            );
        } else if let Some(first_go) = all_go_ids.first() {
            bridge.send_command(
                NativeGuiCommand::ComponentAdd {
                    game_object_id: first_go.clone(),
                    type_name: comp_type,
                },
                format!("Add {short_label}"),
                RefreshFlags::new(true, true, false),
            );
        }
        close_popup = true;
    }

    if close_popup {
        state.add_component_open = false;
        state.add_component_search.clear();
        state.add_component_category_stack.clear();
        state.add_component_selected_idx = 0;
    }
}
