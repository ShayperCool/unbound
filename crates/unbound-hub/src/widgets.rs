use eframe::egui::{self, *};

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub fn brand() -> IconData {
    IconData {
        rgba: include_bytes!(concat!(env!("OUT_DIR"), "/brand.rgba")).to_vec(),
        width: 128,
        height: 128,
    }
}

pub const CONTROL: f32 = 40.;
pub const GAP: f32 = 10.;
pub const ACTION: f32 = 164.;
pub const WIDE_ACTION: f32 = 184.;

pub fn columns(width: f32, count: usize) -> f32 {
    (width - (count - 1) as f32 * GAP) / count as f32
}

pub fn right_action(row: Rect, inset: f32, width: f32) -> Rect {
    Rect::from_center_size(
        row.right_center() - vec2(inset + width / 2., 0.),
        vec2(width, CONTROL),
    )
}

pub struct Assets {
    icons: TextureHandle,
    logo: TextureHandle,
}

impl Assets {
    pub fn new(ctx: &Context) -> Self {
        let mut fonts = FontDefinitions::default();
        let mut headings = fonts.families[&FontFamily::Proportional].clone();
        headings.insert(0, "semibold".into());
        fonts.families.insert(heading(), headings);
        fonts
            .families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .insert(0, "plex".into());
        fonts.font_data.insert(
            "plex".into(),
            FontData::from_static(include_bytes!("../../unbound-editor-ui/fonts/PlexSans.ttf"))
                .into(),
        );
        fonts.font_data.insert(
            "semibold".into(),
            FontData::from_static(include_bytes!(
                "../../unbound-editor-ui/fonts/PlexSans-SemiBold.ttf"
            ))
            .into(),
        );
        ctx.set_fonts(fonts);
        let data = include_bytes!(concat!(env!("OUT_DIR"), "/atlas.rgba"));
        Self {
            icons: ctx.load_texture(
                "icons",
                ColorImage::from_rgba_premultiplied([48, 48 * COUNT], data),
                TextureOptions::LINEAR,
            ),
            logo: ctx.load_texture(
                "logo",
                ColorImage::from_rgba_unmultiplied([128, 128], &brand().rgba),
                TextureOptions::LINEAR,
            ),
        }
    }
}

fn heading() -> FontFamily {
    FontFamily::Name("Plex Semibold".into())
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, heading())
}
pub fn title(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(bold(size))
}

#[derive(Clone, Copy)]
pub struct Style {
    icons: TextureId,
    logo: TextureId,
    pub base: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub edge: Color32,
    pub text: Color32,
    pub soft: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub selected: Color32,
    pub success: Color32,
    pub error: Color32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    Secondary,
    Primary,
    Danger,
    Selected,
    Quiet,
}

impl Style {
    pub fn new(ctx: &Context, assets: &Assets, light: bool) -> Self {
        let gray = |dark, day| Color32::from_gray(if light { day } else { dark });
        let t = Self {
            icons: assets.icons.id(),
            logo: assets.logo.id(),
            base: gray(26, 255),
            panel: gray(21, 245),
            field: gray(34, 245),
            hover: gray(44, 231),
            line: gray(50, 218),
            edge: gray(69, 196),
            text: gray(242, 23),
            soft: gray(184, 72),
            dim: gray(160, 98),
            accent: gray(255, 0),
            on_accent: gray(16, 255),
            selected: gray(52, 225),
            success: gray(216, 48),
            error: gray(255, 0),
        };
        ctx.set_theme(if light { Theme::Light } else { Theme::Dark });
        ctx.global_style_mut(|s| {
            s.spacing.item_spacing = Vec2::splat(GAP);
            s.spacing.button_padding = vec2(12., 8.);
            s.spacing.interact_size.y = 32.;
            s.text_styles
                .insert(TextStyle::Body, FontId::proportional(15.));
            s.text_styles
                .insert(TextStyle::Button, FontId::proportional(15.));
            s.text_styles
                .insert(TextStyle::Small, FontId::proportional(13.));
            let v = &mut s.visuals;
            v.override_text_color = Some(t.text);
            v.hyperlink_color = t.accent;
            v.text_cursor.stroke.color = t.accent;
            v.ime_composition.active_underline_stroke.color = t.accent;
            v.ime_composition.inactive_underline_stroke.color = t.dim;
            v.warn_fg_color = t.accent;
            v.error_fg_color = t.error;
            v.window_fill = t.base;
            v.panel_fill = t.base;
            v.extreme_bg_color = t.field;
            v.window_stroke = Stroke::new(1., t.edge);
            v.window_corner_radius = CornerRadius::same(10);
            v.selection.bg_fill = gray(85, 195);
            v.selection.stroke = Stroke::new(1., t.accent);
            v.widgets.inactive.weak_bg_fill = t.field;
            v.widgets.hovered.weak_bg_fill = t.hover;
            v.widgets.active.weak_bg_fill = t.selected;
            v.widgets.open.weak_bg_fill = t.hover;
            v.widgets.inactive.bg_stroke = Stroke::new(1., t.edge);
            v.widgets.hovered.bg_stroke = Stroke::new(1., t.dim);
            v.widgets.active.bg_stroke = Stroke::new(1., t.accent);
            v.widgets.noninteractive.bg_stroke = Stroke::new(1., t.line);
            v.widgets.noninteractive.fg_stroke.color = t.soft;
        });
        t
    }

    pub fn icon(self, ui: &Ui, at: Pos2, icon: Icon, size: f32, color: Color32) {
        let n = icon as usize as f32;
        let uv = Rect::from_min_max(
            pos2(0., n / COUNT as f32),
            pos2(1., (n + 1.) / COUNT as f32),
        );
        ui.painter().image(
            self.icons,
            Rect::from_center_size(at, Vec2::splat(size)),
            uv,
            color,
        );
    }

    pub fn logo(self, ui: &Ui, at: Pos2) {
        ui.painter().image(
            self.logo,
            Rect::from_center_size(at, Vec2::splat(34.)),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    }

    pub fn card(self, ui: &Ui, r: Rect) {
        ui.painter().rect(
            r,
            10.,
            self.field,
            Stroke::new(1., self.line),
            StrokeKind::Inside,
        );
    }

    pub fn field(self, ui: &mut Ui, text: &mut String, hint: &'static str, width: f32) -> Response {
        ui.add(
            TextEdit::singleline(text)
                .id_salt(hint)
                .hint_text(RichText::new(hint).color(self.dim))
                .frame(
                    Frame::new()
                        .fill(self.field)
                        .inner_margin(Margin::symmetric(12, 0))
                        .corner_radius(8.)
                        .stroke(Stroke::new(1., self.edge)),
                )
                .min_size(vec2(width, CONTROL))
                .align(Align2::LEFT_CENTER),
        )
    }

    pub fn button(
        self,
        ui: &mut Ui,
        r: Rect,
        label: &str,
        icon: Option<Icon>,
        kind: Kind,
    ) -> Response {
        let response = click(ui, r, label);
        self.paint_button(ui, &response, label, icon, kind);
        response
    }

    pub fn icon_button(
        self,
        ui: &mut Ui,
        r: Rect,
        label: &str,
        icon: Icon,
        kind: Kind,
    ) -> Response {
        let response = click(ui, r, label);
        self.paint_button(ui, &response, "", Some(icon), kind);
        response.on_hover_text(if label == "Choose folder" {
            "Browse…"
        } else {
            label
        })
    }

    pub fn action(
        self,
        ui: &mut Ui,
        width: f32,
        label: &str,
        icon: Option<Icon>,
        kind: Kind,
    ) -> bool {
        let (_, r) = ui.allocate_space(vec2(width, CONTROL));
        self.button(ui, r, label, icon, kind).clicked()
    }

    fn paint_button(self, ui: &Ui, res: &Response, label: &str, icon: Option<Icon>, kind: Kind) {
        let r = res.rect;
        let hot = res.hovered() || res.has_focus();
        let (mut bg, mut stroke, ink) = match kind {
            Kind::Primary => (self.accent, Color32::TRANSPARENT, self.on_accent),
            Kind::Plain => (Color32::TRANSPARENT, Color32::TRANSPARENT, self.soft),
            Kind::Quiet => (Color32::TRANSPARENT, self.line, self.text),
            Kind::Selected => (self.selected, self.accent.gamma_multiply(0.45), self.accent),
            Kind::Secondary => (self.field, self.edge, self.text),
            Kind::Danger => (self.field, self.dim, self.error),
        };
        if hot {
            if kind == Kind::Primary {
                bg = bg.lerp_to_gamma(self.on_accent, 0.12);
            } else {
                bg = self.hover;
            }
        }
        if res.has_focus() && !res.hovered() {
            if kind == Kind::Primary {
                ui.painter().rect_stroke(
                    r.expand(3.),
                    11.,
                    Stroke::new(1., self.accent),
                    StrokeKind::Inside,
                );
            } else {
                stroke = self.accent;
            }
        }
        ui.painter()
            .rect(r, 8., bg, Stroke::new(1., stroke), StrokeKind::Inside);
        let pad = if icon.is_some() && !label.is_empty() {
            25.
        } else {
            0.
        };
        let font = bold(15.);
        let w = ui
            .painter()
            .layout_no_wrap(label.to_owned(), font.clone(), ink)
            .size()
            .x;
        if let Some(icon) = icon {
            let center = if label.is_empty() {
                r.center()
            } else {
                pos2(r.center().x - (w + pad) * 0.5 + 8., r.center().y)
            };
            self.icon(
                ui,
                center,
                icon,
                if label.is_empty() { 18. } else { 16. },
                ink,
            );
        }
        if !label.is_empty() {
            ui.painter().text(
                r.center() + vec2(pad * 0.5, 0.),
                Align2::CENTER_CENTER,
                label,
                font,
                ink,
            );
        }
    }

    pub fn dropdown(
        self,
        ui: &mut Ui,
        r: Rect,
        key: &str,
        value: &str,
        items: impl FnOnce(&mut Ui),
    ) {
        let response = click(ui, r, &format!("{key}, {value}"));
        let highlight = response.hovered() || response.has_focus();
        ui.painter().rect(
            r,
            8.,
            if highlight { self.hover } else { self.field },
            Stroke::new(1., if highlight { self.dim } else { self.edge }),
            StrokeKind::Inside,
        );
        text(
            ui,
            r.left_center() + vec2(13., 0.),
            r.width() - 42.,
            value,
            bold(15.),
            self.text,
        );
        self.icon(
            ui,
            r.right_center() - vec2(17., 0.),
            Icon::ChevronDown,
            14.,
            self.dim,
        );
        Popup::from_toggle_button_response(&response)
            .width(r.width().max(180.))
            .show(items);
    }
}

pub fn click(ui: &mut Ui, r: Rect, label: &str) -> Response {
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    let res = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    res.widget_info(|| WidgetInfo::labeled(egui::Role::Button, res.enabled(), label));
    res
}

pub fn text(ui: &Ui, at: Pos2, width: f32, label: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.));
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(at - vec2(0., galley.size().y * 0.5), galley, color);
}

pub fn choice(ui: &mut Ui, selected: bool, label: &str) -> bool {
    if ui.selectable_label(selected, label).clicked() {
        ui.close();
        true
    } else {
        false
    }
}

pub fn panel<R>(ui: &mut Ui, rect: Rect, id: &str, body: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.shrink_clip_rect(rect);
    body(&mut child)
}

pub fn bytes(value: u64) -> String {
    if value >= 1 << 30 {
        format!("{:.2} GB", value as f64 / (1u64 << 30) as f64)
    } else if value >= 1 << 20 {
        format!("{:.1} MB", value as f64 / (1u64 << 20) as f64)
    } else if value >= 1024 {
        format!("{:.1} KB", value as f64 / 1024.)
    } else {
        format!("{value} B")
    }
}
