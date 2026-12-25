//! Asset tile, list row, sub-asset, scope chip, layout toggle, drag ghost, and vector icon
//! rendering for the Project Browser.

use super::{
    InlineRenameState, LIST_ROW_H, ProjectAction, TILE_LABEL_H, TILE_PAD,
    actions::paint_inline_rename_editor, search::asset_extension_lower,
};
use crate::{
    state::{AssetEntry, ProjectBrowserLayout, SubAssetEntry},
    theme::Theme,
    thumbnails::ThumbnailEntry,
    widgets,
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProjectIconKind {
    Favorites,
    Folder,
    FolderOpen,
    FolderFavorite,
    Scene,
    Prefab,
    Script,
    Material,
    Texture,
    Audio,
    Shader,
    Mesh,
    Animation,
    Animator,
    Font,
    ScriptableObject,
    Asset,
}

/// Paints a compact inline scope chip button (`In All`, `In Assets`, `In Packages`, `In Current Folder`).
pub(super) fn paint_scope_chip(ui: &mut Ui, theme: &Theme, label: &str, active: bool) -> Response {
    let fg = if active { theme.text } else { theme.text_2 };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(10.5), fg);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 12.0, 18.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if active {
            theme.selected_strong
        } else if resp.hovered() {
            theme.hover
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if active {
            Stroke::new(1.0, theme.sem_prefab)
        } else if resp.hovered() {
            Stroke::new(1.0, theme.border_strong)
        } else {
            Stroke::new(1.0, theme.border)
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(4),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(10.5),
            if active || resp.hovered() {
                theme.text
            } else {
                theme.text_2
            },
        );
    }
    resp
}

/// Paints a compact vector 1-Column / 2-Column layout toggle button in the Project subbar.
pub(super) fn paint_layout_toggle_button(
    ui: &mut Ui,
    theme: &Theme,
    layout: ProjectBrowserLayout,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(21., 22.), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, theme.small_radius(), theme.hover);
    }
    let icon = match layout {
        ProjectBrowserLayout::TwoColumn => widgets::IconKind::Layout,
        ProjectBrowserLayout::OneColumn => widgets::IconKind::Hierarchy,
    };
    widgets::paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(16., 16.)),
        icon,
        theme.text,
    );
    let tip = match layout {
        ProjectBrowserLayout::TwoColumn => "Two Column Layout (click for One Column)",
        ProjectBrowserLayout::OneColumn => "One Column Layout (click for Two Column)",
    };
    resp.on_hover_text(tip)
}

/// Paints a crisp filled vector disclosure triangle (no Unicode font glyphs).
pub(super) fn paint_disclosure_triangle(
    painter: &egui::Painter,
    center: Pos2,
    expanded: bool,
    color: Color32,
) {
    widgets::paint_icon(
        painter,
        Rect::from_center_size(center, vec2(12., 12.)),
        if expanded {
            widgets::IconKind::ChevronDown
        } else {
            widgets::IconKind::ChevronRight
        },
        color,
    );
}

/// Fits a thumbnail with `aspect = width / height` inside `bounds`, centered with zero distortion.
fn fit_thumbnail_rect(bounds: Rect, aspect: f32) -> Rect {
    let bw = bounds.width().max(1.0);
    let bh = bounds.height().max(1.0);
    let a = aspect.clamp(0.15, 6.0);
    let (w, h) = if bw / bh > a {
        (bh * a, bh)
    } else {
        (bw, bw / a)
    };
    Rect::from_center_size(bounds.center(), vec2(w.max(4.0), h.max(4.0)))
}

/// Paints a tight, dense Unity-style asset tile with live GPU thumbnail (or crisp vector icon
/// fallback), optional circular `>` sub-asset expand button, and single-line label.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_dense_tile(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    size: egui::Vec2,
    is_selected: bool,
    is_drop_target: bool,
    sub_expanded: bool,
    thumbnail: Option<ThumbnailEntry>,
) -> (Response, bool) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let expand_btn_rect = asset.has_sub_assets.then(|| {
        Rect::from_center_size(
            pos2(rect.right() - 8.5, rect.center().y - TILE_LABEL_H * 0.35),
            vec2(14.0, 14.0),
        )
    });
    let expand_clicked = expand_btn_rect.is_some_and(|r| {
        resp.clicked()
            && ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| r.expand(2.5).contains(p))
    });

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = theme.small_radius();

        if is_selected {
            painter.rect(
                rect,
                radius,
                theme.selected_strong,
                Stroke::new(1.0, theme.sem_prefab),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            painter.rect_filled(rect, radius, theme.hover);
        }
        if is_drop_target && resp.hovered() {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(1.5, theme.sem_prefab),
                egui::StrokeKind::Inside,
            );
        }

        let icon_kind = classify_asset_icon(&asset.asset_type, &asset.path, asset.is_folder);

        // Tight icon / GPU thumbnail box (~74% of tile height) with compact padding.
        let icon_area_h = (rect.height() - TILE_LABEL_H - TILE_PAD * 2.0).max(16.0);
        let icon_side = (icon_area_h - 6.0)
            .max(16.0)
            .min(rect.width() - TILE_PAD * 2.0 - if asset.has_sub_assets { 6.0 } else { 0.0 });
        let icon_center = pos2(
            rect.center().x - if asset.has_sub_assets { 2.0 } else { 0.0 },
            rect.top() + TILE_PAD + 3.0 + icon_side * 0.5,
        );
        let icon_rect = Rect::from_center_size(icon_center, vec2(icon_side, icon_side));

        if let Some(thumb) = thumbnail {
            let draw_rect = fit_thumbnail_rect(icon_rect, thumb.aspect());
            painter.rect_filled(icon_rect, CornerRadius::same(3), theme.bg);
            painter.image(
                thumb.egui_id,
                draw_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.rect_stroke(
                icon_rect,
                CornerRadius::same(3),
                Stroke::new(1.0, theme.border),
                egui::StrokeKind::Inside,
            );
        } else {
            paint_asset_icon(painter, icon_rect, icon_kind, theme);
        }

        // Unity-style circular `>` / `<` expand button on multi-asset files (sprite sheets, FBX).
        if let Some(btn_r) = expand_btn_rect {
            let btn_hovered = ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| btn_r.expand(2.5).contains(p));
            let fill = if sub_expanded {
                theme.sem_prefab
            } else if btn_hovered {
                theme.elevated
            } else {
                theme.panel_alt
            };
            let stroke_col = if sub_expanded || btn_hovered {
                theme.sem_prefab
            } else {
                theme.border_strong
            };
            painter.circle(btn_r.center(), 6.5, fill, Stroke::new(1.0, stroke_col));
            let arrow_col = if sub_expanded {
                theme.selected_text()
            } else if btn_hovered {
                theme.text
            } else {
                theme.text_2
            };
            let c = btn_r.center();
            let dir = if sub_expanded { -1.0 } else { 1.0 };
            painter.add(egui::Shape::convex_polygon(
                vec![
                    pos2(c.x - 1.8 * dir, c.y - 3.0),
                    pos2(c.x + 2.4 * dir, c.y),
                    pos2(c.x - 1.8 * dir, c.y + 3.0),
                ],
                arrow_col,
                Stroke::NONE,
            ));
        }

        // Crisp single-line truncated filename directly below icon.
        let label_rect = Rect::from_min_max(
            pos2(rect.left() + TILE_PAD, rect.bottom() - TILE_LABEL_H - 2.0),
            pos2(rect.right() - TILE_PAD, rect.bottom() - 2.0),
        );
        let label_text = display_asset_name(asset);
        let text_col = theme.text;
        let truncated = truncate_single_line(
            painter,
            label_text,
            FontId::proportional(12.),
            label_rect.width().max(12.0),
        );
        let galley = painter.layout_no_wrap(truncated, FontId::proportional(12.), text_col);
        let tx = (label_rect.center().x - galley.size().x * 0.5).max(label_rect.left());
        let ty = label_rect.center().y - galley.size().y * 0.5;
        painter
            .with_clip_rect(label_rect)
            .galley(pos2(tx, ty), galley, text_col);
    }
    (resp.on_hover_text(&asset.path), expand_clicked)
}

/// Paints an inline expanded sub-asset tile (Sprite from sprite sheet, Mesh/Material/Clip from FBX).
pub(super) fn paint_sub_asset_tile(
    ui: &mut Ui,
    theme: &Theme,
    sub: &SubAssetEntry,
    size: egui::Vec2,
    is_selected: bool,
    thumbnail: Option<ThumbnailEntry>,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = theme.small_radius();
        let bg = if is_selected {
            theme.selected_strong
        } else if resp.hovered() {
            theme.hover
        } else {
            theme.panel_alt
        };
        let border_col = if is_selected {
            theme.sem_prefab
        } else {
            theme.border
        };
        painter.rect(
            rect,
            radius,
            bg,
            Stroke::new(1.0, border_col),
            egui::StrokeKind::Inside,
        );
        // Subtle left accent stripe indicating inline sub-asset membership.
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 1.0, rect.top() + 3.0),
                pos2(rect.left() + 3.0, rect.bottom() - 3.0),
            ),
            CornerRadius::same(1),
            theme.sem_prefab.linear_multiply(0.75),
        );

        let icon_area_h = (rect.height() - TILE_LABEL_H - TILE_PAD * 2.0).max(16.0);
        let icon_side = (icon_area_h - 8.0)
            .max(16.0)
            .min(rect.width() - TILE_PAD * 2.0 - 4.0);
        let icon_center = pos2(
            rect.center().x + 1.0,
            rect.top() + TILE_PAD + 3.0 + icon_side * 0.5,
        );
        let icon_rect = Rect::from_center_size(icon_center, vec2(icon_side, icon_side));

        if let Some(thumb) = thumbnail {
            let draw_rect = fit_thumbnail_rect(icon_rect, thumb.aspect());
            painter.rect_filled(icon_rect, CornerRadius::same(3), theme.bg);
            painter.image(
                thumb.egui_id,
                draw_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.rect_stroke(
                icon_rect,
                CornerRadius::same(3),
                Stroke::new(1.0, theme.border),
                egui::StrokeKind::Inside,
            );
        } else {
            let icon_kind = classify_asset_icon(&sub.type_name, &sub.asset_path, false);
            paint_asset_icon(painter, icon_rect, icon_kind, theme);
        }

        let label_rect = Rect::from_min_max(
            pos2(
                rect.left() + TILE_PAD + 2.0,
                rect.bottom() - TILE_LABEL_H - 2.0,
            ),
            pos2(rect.right() - TILE_PAD, rect.bottom() - 2.0),
        );
        let truncated = truncate_single_line(
            painter,
            &sub.name,
            FontId::proportional(11.0),
            label_rect.width().max(12.0),
        );
        let galley = painter.layout_no_wrap(truncated, FontId::proportional(11.0), theme.text_2);
        let tx = (label_rect.center().x - galley.size().x * 0.5).max(label_rect.left());
        let ty = label_rect.center().y - galley.size().y * 0.5;
        painter
            .with_clip_rect(label_rect)
            .galley(pos2(tx, ty), galley, theme.text_2);
    }
    resp.on_hover_text(format!(
        "{} ({})\nSub-asset of {}",
        sub.name, sub.short_type, sub.asset_path
    ))
}

/// Paints an indented child row for an expanded sub-asset in Two Column List view.
pub(super) fn paint_sub_asset_list_row(
    ui: &mut Ui,
    theme: &Theme,
    sub: &SubAssetEntry,
    idx: usize,
    is_selected: bool,
    thumbnail: Option<ThumbnailEntry>,
) -> Response {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, LIST_ROW_H), Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if is_selected {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.selected_strong);
        } else if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.hover);
        } else if idx % 2 == 1 {
            painter.rect_filled(rect, CornerRadius::ZERO, theme.panel_alt);
        }

        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 30.0, rect.center().y), vec2(15.0, 15.0));
        if let Some(thumb) = thumbnail {
            let draw_rect = fit_thumbnail_rect(icon_rect, thumb.aspect());
            painter.image(
                thumb.egui_id,
                draw_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let icon_kind = classify_asset_icon(&sub.type_name, &sub.asset_path, false);
            paint_asset_icon(painter, icon_rect, icon_kind, theme);
        }

        let type_galley = painter.layout_no_wrap(
            sub.short_type.clone(),
            FontId::proportional(10.0),
            theme.text_3,
        );
        let type_x = (rect.right() - type_galley.size().x - 8.0).max(rect.left() + 80.0);
        painter.galley(
            pos2(type_x, rect.center().y - type_galley.size().y * 0.5),
            type_galley,
            theme.text_3,
        );

        let text_left = icon_rect.right() + 7.0;
        let text_right = (type_x - 8.0).max(text_left + 16.0);
        let text_col = if is_selected {
            theme.text
        } else {
            theme.text_2
        };
        let name_galley =
            painter.layout_no_wrap(sub.name.clone(), FontId::proportional(11.0), text_col);
        let text_rect =
            Rect::from_min_max(pos2(text_left, rect.top()), pos2(text_right, rect.bottom()));
        painter.with_clip_rect(text_rect).galley(
            pos2(
                text_rect.left(),
                rect.center().y - name_galley.size().y * 0.5,
            ),
            name_galley,
            text_col,
        );
    }
    resp.on_hover_text(format!("{} ({})", sub.name, sub.short_type))
}

/// Paints a compact 1-row list item when `project_icon_size <= 22.0` in Two Column layout.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_list_row(
    ui: &mut Ui,
    theme: &Theme,
    asset: &AssetEntry,
    idx: usize,
    is_selected: bool,
    show_parent_path: bool,
    is_drop_target: bool,
    sub_expanded: bool,
    rename_state: &mut Option<InlineRenameState>,
    actions: &mut Vec<ProjectAction>,
) -> (Response, bool) {
    let avail_w = ui.available_width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, LIST_ROW_H), Sense::click_and_drag());
    let chev_rect = asset.has_sub_assets.then(|| {
        Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(12.0, 12.0))
    });
    let expand_clicked = chev_rect.is_some_and(|r| {
        resp.clicked()
            && ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| r.expand(2.5).contains(p))
    });
    let is_renaming = rename_state
        .as_ref()
        .is_some_and(|r| r.source_path == asset.path);

    if ui.is_rect_visible(rect) {
        let (text_left, text_right) = {
            let painter = ui.painter();
            if is_selected {
                painter.rect_filled(rect, CornerRadius::ZERO, theme.selected_strong);
            } else if resp.hovered() {
                painter.rect_filled(rect, CornerRadius::ZERO, theme.hover);
            } else if idx % 2 == 1 {
                painter.rect_filled(rect, CornerRadius::ZERO, theme.panel_alt);
            }
            if is_drop_target && resp.hovered() {
                painter.rect_stroke(
                    rect.shrink(1.0),
                    CornerRadius::same(2),
                    Stroke::new(1.5, theme.sem_prefab),
                    egui::StrokeKind::Inside,
                );
            }

            if let Some(cr) = chev_rect {
                paint_disclosure_triangle(
                    painter,
                    cr.center(),
                    sub_expanded,
                    if resp.hovered() {
                        theme.text
                    } else {
                        theme.text_3
                    },
                );
            }

            let icon_kind = classify_asset_icon(&asset.asset_type, &asset.path, asset.is_folder);
            let icon_rect =
                Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(15.0, 15.0));
            paint_asset_icon(painter, icon_rect, icon_kind, theme);

            let type_badge = if asset.is_folder {
                "Folder"
            } else {
                asset.short_type.as_str()
            };
            let type_galley = painter.layout_no_wrap(
                type_badge.to_string(),
                FontId::proportional(10.0),
                theme.text_3,
            );
            let type_x = (rect.right() - type_galley.size().x - 8.0).max(rect.left() + 80.0);
            painter.galley(
                pos2(type_x, rect.center().y - type_galley.size().y * 0.5),
                type_galley,
                theme.text_3,
            );

            let text_left = icon_rect.right() + 7.0;
            let text_right = (type_x - 8.0).max(text_left + 16.0);
            (text_left, text_right)
        };

        if is_renaming {
            let edit_rect =
                Rect::from_min_max(pos2(text_left, rect.top()), pos2(text_right, rect.bottom()));
            paint_inline_rename_editor(ui, edit_rect, rename_state, actions);
        } else {
            let painter = ui.painter();
            let text_col = if is_selected {
                theme.text
            } else {
                theme.text_2
            };
            let name_galley =
                painter.layout_no_wrap(asset.name.clone(), FontId::proportional(11.5), text_col);
            let mut name_clip_right = text_right;

            if show_parent_path && !asset.parent_folder.is_empty() {
                let avail_mid = text_right - text_left;
                let path_max_w =
                    (avail_mid - name_galley.size().x.min(avail_mid * 0.55) - 10.0).max(0.0);
                if path_max_w >= 48.0 {
                    let path_galley = painter.layout_no_wrap(
                        asset.parent_folder.clone(),
                        FontId::proportional(10.0),
                        theme.text_3,
                    );
                    let draw_w = path_galley.size().x.min(path_max_w);
                    let path_left = text_right - draw_w;
                    let path_rect = Rect::from_min_max(
                        pos2(path_left, rect.top()),
                        pos2(text_right, rect.bottom()),
                    );
                    let draw_x = if path_galley.size().x <= path_max_w {
                        path_left
                    } else {
                        text_right - path_galley.size().x
                    };
                    painter.with_clip_rect(path_rect).galley(
                        pos2(draw_x, rect.center().y - path_galley.size().y * 0.5),
                        path_galley,
                        theme.text_3,
                    );
                    name_clip_right = (path_left - 8.0).max(text_left + 16.0);
                }
            }

            let text_rect = Rect::from_min_max(
                pos2(text_left, rect.top()),
                pos2(name_clip_right, rect.bottom()),
            );
            painter.with_clip_rect(text_rect).galley(
                pos2(
                    text_rect.left(),
                    rect.center().y - name_galley.size().y * 0.5,
                ),
                name_galley,
                text_col,
            );
        }
    }
    (resp.on_hover_text(&asset.path), expand_clicked)
}

pub(super) fn classify_asset_icon(
    asset_type: &str,
    path: &str,
    is_folder: bool,
) -> ProjectIconKind {
    if is_folder {
        return ProjectIconKind::Folder;
    }
    let ext = asset_extension_lower(path);
    let lower_type = asset_type.to_ascii_lowercase();

    if ext == "unity" || lower_type.contains("sceneasset") {
        ProjectIconKind::Scene
    } else if ext == "prefab" || lower_type.contains("prefab") {
        ProjectIconKind::Prefab
    } else if ext == "cs" || lower_type.contains("monoscript") {
        ProjectIconKind::Script
    } else if ext == "mat" || lower_type.contains("material") {
        ProjectIconKind::Material
    } else if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "exr" | "bmp" | "tif" | "tiff" | "hdr" | "webp"
    ) || lower_type.contains("texture")
        || lower_type.contains("sprite")
    {
        ProjectIconKind::Texture
    } else if matches!(
        ext.as_str(),
        "wav" | "ogg" | "mp3" | "aif" | "aiff" | "flac"
    ) || lower_type.contains("audioclip")
    {
        ProjectIconKind::Audio
    } else if matches!(
        ext.as_str(),
        "shader" | "hlsl" | "cginc" | "compute" | "shadergraph" | "shadersubgraph"
    ) || lower_type.contains("shader")
    {
        ProjectIconKind::Shader
    } else if matches!(
        ext.as_str(),
        "fbx" | "obj" | "glb" | "gltf" | "dae" | "3ds" | "blend" | "mesh"
    ) || lower_type.contains("mesh")
    {
        ProjectIconKind::Mesh
    } else if ext == "anim" || lower_type.contains("animationclip") {
        ProjectIconKind::Animation
    } else if ext == "controller"
        || ext == "overridecontroller"
        || lower_type.contains("animatorcontroller")
    {
        ProjectIconKind::Animator
    } else if matches!(ext.as_str(), "ttf" | "otf" | "fnt" | "fontsettings")
        || lower_type.contains("font")
    {
        ProjectIconKind::Font
    } else if ext == "asset" || lower_type.contains("scriptableobject") {
        ProjectIconKind::ScriptableObject
    } else {
        ProjectIconKind::Asset
    }
}

/// Paints crisp filled/tinted asset icons directly with `egui::Painter`, cleanly proportioned
/// from 14px list/tree rows up to 96px grid tiles.
pub(super) fn paint_asset_icon(
    painter: &egui::Painter,
    rect: Rect,
    kind: ProjectIconKind,
    theme: &Theme,
) {
    use ProjectIconKind as P;
    use widgets::IconKind as I;
    let (icon, tint) = match kind {
        P::Folder => (
            I::Folder,
            if theme.dark_mode && rect.width() <= 16. {
                Color32::from_rgb(0xab, 0xba, 0xcf)
            } else if theme.dark_mode {
                Color32::from_rgb(0x96, 0xa9, 0xc0)
            } else {
                theme.text_2
            },
        ),
        P::FolderOpen => (
            I::FolderOpen,
            if theme.dark_mode {
                Color32::from_rgb(0x96, 0xa9, 0xc0)
            } else {
                theme.text_2
            },
        ),
        P::Favorites => (I::Star, theme.text_2),
        P::FolderFavorite => (I::Folder, theme.sem_warn),
        P::Prefab => (I::Prefab, theme.sem_prefab),
        P::Scene => (I::Scene, theme.sem_prefab),
        P::Audio => (I::Audio, theme.sem_warn),
        P::Material => (
            I::Material,
            if theme.dark_mode {
                Color32::from_rgb(0xd3, 0xb4, 0x95)
            } else {
                theme.text
            },
        ),
        P::Script => (
            I::Script,
            if theme.dark_mode {
                Color32::from_rgb(0x76, 0xd9, 0xad)
            } else {
                theme.sem_ok
            },
        ),
        P::Mesh => (I::Mesh, theme.sem_y),
        P::Animator => (I::Animator, theme.sem_warn),
        P::Animation => (
            I::Animation,
            if theme.dark_mode {
                Color32::from_rgb(0x9e, 0xb7, 0xfc)
            } else {
                theme.sem_prefab
            },
        ),
        P::Texture => (
            I::Texture,
            if theme.dark_mode {
                Color32::from_rgb(0x83, 0xcc, 0xdd)
            } else {
                theme.sem_ok
            },
        ),
        P::Shader => (I::Shader, theme.text_2),
        P::ScriptableObject => (I::ScriptableObject, theme.sem_ok),
        P::Font => (I::Font, theme.text),
        P::Asset => (I::Asset, theme.text_2),
    };
    widgets::paint_icon(painter, rect, icon, tint);
}

fn display_asset_name(asset: &AssetEntry) -> &str {
    if asset.is_folder {
        return asset.name.as_str();
    }
    asset
        .name
        .rsplit_once('.')
        .map(|(stem, _)| {
            if stem.is_empty() {
                asset.name.as_str()
            } else {
                stem
            }
        })
        .unwrap_or(asset.name.as_str())
}

fn truncate_single_line(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    max_width: f32,
) -> String {
    if max_width <= 8.0 {
        return String::new();
    }
    let full = painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE);
    if full.size().x <= max_width {
        return text.to_string();
    }
    let ellipsis = "...";
    let mut lo = 0usize;
    let chars: Vec<char> = text.chars().collect();
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push_str(ellipsis);
        let g = painter.layout_no_wrap(candidate, font.clone(), Color32::WHITE);
        if g.size().x <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push_str(ellipsis);
    out
}

pub(super) fn paint_asset_drag_ghost(
    ctx: &egui::Context,
    theme: &Theme,
    pos: Pos2,
    label: &str,
    icon: ProjectIconKind,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::NULL.with("project_asset_drag_ghost"),
    ));
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(11.0), theme.text);
    let size = vec2(galley.size().x + 30.0, 22.0);
    let rect = Rect::from_min_size(pos + vec2(12.0, 10.0), size);
    painter.rect(
        rect,
        CornerRadius::same(4),
        theme.elevated,
        Stroke::new(1.0, theme.sem_prefab),
        egui::StrokeKind::Inside,
    );
    paint_asset_icon(
        &painter,
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), vec2(14.0, 14.0)),
        icon,
        theme,
    );
    painter.galley(
        pos2(rect.left() + 23.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme.text,
    );
}
