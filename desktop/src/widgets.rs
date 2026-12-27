use crate::theme::ThemeTokens;
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Response,
    Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2,
};
use std::sync::atomic::{AtomicBool, Ordering};

pub static HAS_FLUENT_ICONS: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
pub enum IconKind {
    Home,
    Search,
    Library,
    Download,
    Check,
    Settings,
    Play,
    Pause,
    Next,
    Prev,
    Heart,
    HeartOutline,
    MoreVert,
    Video,
    MusicNote,
    Lyrics,
    Queue,
    Shuffle,
    Repeat,
    RepeatOne,
    Folder,
    Refresh,
    ThumbDown,
    Plus,
    Playlist,
    Volume,
    Fullscreen,
    Close,
    Back,
    Expand,
}

fn brighten(c: Color32, delta: u8) -> Color32 {
    Color32::from_rgb(
        c.r().saturating_add(delta),
        c.g().saturating_add(delta),
        c.b().saturating_add(delta),
    )
}

pub fn m3_chip(ui: &mut Ui, label: &str, active: bool, tokens: &ThemeTokens) -> Response {
    let font = FontId::proportional(13.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
    let w = (galley.size().x + 32.0).max(56.0);
    let (rect, response) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            if response.hovered() {
                brighten(tokens.primary, 14)
            } else {
                tokens.primary
            }
        } else if response.hovered() {
            tokens.surface_container_highest
        } else {
            tokens.surface_container_high
        };
        let fg = if active {
            tokens.on_primary
        } else {
            tokens.on_surface
        };
        let stroke = if active {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, tokens.outline_variant)
        };
        ui.painter()
            .rect(rect, CornerRadius::same(18), bg, stroke, StrokeKind::Inside);
        ui.painter()
            .text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    }
    response
}

pub fn m3_button(ui: &mut Ui, label: &str, filled: bool, tokens: &ThemeTokens) -> Response {
    let font = FontId::proportional(13.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
    let w = (galley.size().x + 36.0).max(68.0);
    let (rect, response) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if filled {
            if response.hovered() {
                brighten(tokens.primary, 14)
            } else {
                tokens.primary
            }
        } else if response.hovered() {
            tokens.surface_container_highest
        } else {
            tokens.secondary_container
        };
        let fg = if filled {
            tokens.on_primary
        } else {
            tokens.on_secondary_container
        };
        let stroke = if filled {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, tokens.outline_variant)
        };
        ui.painter()
            .rect(rect, CornerRadius::same(18), bg, stroke, StrokeKind::Inside);
        ui.painter()
            .text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    }
    response
}

pub fn m3_menu_item(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    danger: bool,
    tokens: &ThemeTokens,
) -> Response {
    let w = ui.available_width().max(240.0);
    let (rect, response) = ui.allocate_exact_size(vec2(w, 38.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(10), tokens.surface_container_highest);
        }
        let icon_col = if danger {
            tokens.error
        } else {
            tokens.on_surface_variant
        };
        let text_col = if danger {
            tokens.error
        } else {
            tokens.on_surface
        };
        let icon_rect = Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(18.0, 18.0));
        paint_icon(ui.painter(), icon_rect, icon, icon_col);
        let text_clip = Rect::from_min_max(pos2(rect.left() + 40.0, rect.top()), pos2(rect.right() - 10.0, rect.bottom()));
        ui.painter().with_clip_rect(text_clip).text(
            pos2(rect.left() + 42.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            text_col,
        );
    }
    response
}

pub fn m3_setting_divider(ui: &mut Ui, tokens: &ThemeTokens) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(40.0), 1.0), Sense::hover());
    ui.painter().line_segment(
        [pos2(rect.left(), rect.center().y), pos2(rect.right(), rect.center().y)],
        Stroke::new(1.0_f32, tokens.outline_variant),
    );
    ui.add_space(6.0);
}

pub fn m3_playlist_row(
    ui: &mut Ui,
    name: &str,
    track_count: i64,
    covers: &[TextureHandle],
    tokens: &ThemeTokens,
) -> Response {
    let w = ui.available_width().max(260.0);
    let (rect, response) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(12), tokens.surface_container_highest);
        }
        let cover_rect = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 20.0), vec2(40.0, 40.0));
        paint_playlist_cover(ui, cover_rect, 8.0, covers, tokens);

        let text_clip = Rect::from_min_max(
            pos2(rect.left() + 56.0, rect.top()),
            pos2(rect.right() - 12.0, rect.bottom()),
        );
        let painter = ui.painter().with_clip_rect(text_clip);
        painter.text(
            pos2(rect.left() + 58.0, rect.center().y - 8.5),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(14.0),
            tokens.on_surface,
        );
        painter.text(
            pos2(rect.left() + 58.0, rect.center().y + 9.0),
            Align2::LEFT_CENTER,
            format!("{} tracks", track_count),
            FontId::proportional(12.0),
            tokens.on_surface_variant,
        );
    }
    response
}

pub fn m3_switch(ui: &mut Ui, on: &mut bool, tokens: &ThemeTokens) -> Response {
    let desired_size = vec2(48.0, 26.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let track_color = if *on {
            tokens.primary
        } else {
            tokens.surface_container_highest
        };
        let border_stroke = if *on {
            Stroke::NONE
        } else {
            Stroke::new(1.5_f32, tokens.on_surface_variant)
        };
        let radius = rect.height() * 0.5;
        ui.painter()
            .rect(rect, radius, track_color, border_stroke, egui::StrokeKind::Inside);

        let thumb_r = egui::lerp(7.5..=10.0, how_on);
        let x = egui::lerp((rect.left() + 13.0)..=(rect.right() - 13.0), how_on);
        let thumb_color = if *on {
            tokens.on_primary
        } else {
            tokens.on_surface_variant
        };
        ui.painter()
            .circle_filled(pos2(x, rect.center().y), thumb_r, thumb_color);
    }
    response
}

pub fn icon_button(
    ui: &mut Ui,
    size: f32,
    icon: IconKind,
    color: Color32,
    hover_bg: Color32,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), size * 0.48, hover_bg);
    }
    let icon_rect = Rect::from_center_size(rect.center(), vec2(size * 0.56, size * 0.56));
    paint_icon(ui.painter(), icon_rect, icon, color);
    if !tooltip.is_empty() {
        response.clone().on_hover_text(tooltip)
    } else {
        response
    }
}

pub fn fab_play_button(
    ui: &mut Ui,
    size: f32,
    playing: bool,
    tokens: &ThemeTokens,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let bg = if response.hovered() {
        Color32::from_rgb(
            tokens.primary.r().saturating_add(14),
            tokens.primary.g().saturating_add(14),
            tokens.primary.b().saturating_add(14),
        )
    } else {
        tokens.primary
    };
    ui.painter().circle_filled(rect.center(), size * 0.5, bg);
    let icon = if playing {
        IconKind::Pause
    } else {
        IconKind::Play
    };
    let icon_rect = Rect::from_center_size(rect.center(), vec2(size * 0.48, size * 0.48));
    paint_icon(ui.painter(), icon_rect, icon, tokens.on_primary);
    response.on_hover_text(if playing { "Pause (Space)" } else { "Play (Space)" })
}

pub fn artwork_box(
    ui: &mut Ui,
    size: Vec2,
    rounding: f32,
    tex: Option<&TextureHandle>,
    tokens: &ThemeTokens,
) -> Rect {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    paint_artwork(ui, rect, rounding, tex, tokens);
    rect
}

pub fn paint_artwork(
    ui: &Ui,
    rect: Rect,
    rounding: f32,
    tex: Option<&TextureHandle>,
    tokens: &ThemeTokens,
) {
    let cr = CornerRadius::same(rounding.round() as u8);
    if let Some(t) = tex {
        egui::Image::from_texture(t)
            .fit_to_exact_size(rect.size())
            .corner_radius(cr)
            .paint_at(ui, rect);
        ui.painter().rect_stroke(
            rect,
            cr,
            Stroke::new(1.0_f32, tokens.outline_variant),
            egui::StrokeKind::Inside,
        );
    } else {
        ui.painter().rect_filled(rect, cr, tokens.surface_container_high);
        let icon_sz = (rect.width().min(rect.height()) * 0.42).clamp(14.0, 44.0);
        paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), vec2(icon_sz, icon_sz)),
            IconKind::MusicNote,
            tokens.primary,
        );
    }
}

pub fn paint_playlist_cover(
    ui: &Ui,
    rect: Rect,
    rounding: f32,
    covers: &[TextureHandle],
    tokens: &ThemeTokens,
) {
    let r = rounding.round() as u8;
    let cr = CornerRadius::same(r);
    if covers.len() >= 4 {
        ui.painter()
            .rect_filled(rect, cr, tokens.surface_container_high);
        let half = rect.size() * 0.5;
        let q_rects = [
            Rect::from_min_size(rect.left_top(), half),
            Rect::from_min_size(pos2(rect.left() + half.x, rect.top()), half),
            Rect::from_min_size(pos2(rect.left(), rect.top() + half.y), half),
            Rect::from_min_size(rect.left_top() + half, half),
        ];
        let q_corners = [
            CornerRadius {
                nw: r,
                ne: 0,
                sw: 0,
                se: 0,
            },
            CornerRadius {
                nw: 0,
                ne: r,
                sw: 0,
                se: 0,
            },
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: r,
                se: 0,
            },
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: 0,
                se: r,
            },
        ];
        for i in 0..4 {
            egui::Image::from_texture(&covers[i])
                .fit_to_exact_size(q_rects[i].size())
                .corner_radius(q_corners[i])
                .paint_at(ui, q_rects[i]);
        }
        ui.painter().rect_stroke(
            rect,
            cr,
            Stroke::new(1.0_f32, tokens.outline_variant),
            StrokeKind::Inside,
        );
    } else if let Some(first) = covers.first() {
        paint_artwork(ui, rect, rounding, Some(first), tokens);
    } else {
        ui.painter()
            .rect_filled(rect, cr, tokens.surface_container_high);
        let icon_sz = (rect.width().min(rect.height()) * 0.42).clamp(16.0, 44.0);
        paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), vec2(icon_sz, icon_sz)),
            IconKind::Playlist,
            tokens.primary,
        );
        ui.painter().rect_stroke(
            rect,
            cr,
            Stroke::new(1.0_f32, tokens.outline_variant),
            StrokeKind::Inside,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressBarStyle {
    Wavy,
    Flat,
    Pill,
    Segmented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbStyle {
    Dot,
    Bar,
    Pill,
    Hidden,
}

/// Pure scrubbing state resolver: preview continuously during drag with zero seeks,
/// and commit exactly once when drag stops or on a standalone click.
pub fn resolve_scrub_interaction(
    clicked: bool,
    dragged: bool,
    drag_stopped: bool,
    pointer_ratio: Option<f32>,
    prev_preview: Option<f32>,
) -> (Option<f32>, Option<f32>) {
    if dragged {
        (pointer_ratio.or(prev_preview), None)
    } else if drag_stopped {
        (None, pointer_ratio.or(prev_preview))
    } else if clicked {
        (None, pointer_ratio)
    } else {
        (None, None)
    }
}

pub fn wavy_slider(
    ui: &mut Ui,
    width: f32,
    height: f32,
    ratio: f32,
    duration_secs: f32,
    playing: bool,
    phase: f64,
    scrub_preview: &mut Option<f32>,
    bar_style: ProgressBarStyle,
    thumb_style: ThumbStyle,
    tokens: &ThemeTokens,
) -> Option<f32> {
    let (rect, response) =
        ui.allocate_exact_size(vec2(width.max(60.0), height), Sense::click_and_drag());
    let pointer_ratio = response
        .interact_pointer_pos()
        .map(|pos| ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
    let (next_preview, commit_ratio) = resolve_scrub_interaction(
        response.clicked(),
        response.dragged(),
        response.drag_stopped(),
        pointer_ratio,
        *scrub_preview,
    );
    *scrub_preview = next_preview;

    let clamped = commit_ratio.or(next_preview).unwrap_or(ratio).clamp(0.0, 1.0);
    let cy = rect.center().y;
    let fill_x = rect.left() + clamped * rect.width();

    if (response.hovered() || response.dragged()) && duration_secs > 0.0 {
        if let Some(pos) = response.interact_pointer_pos().or_else(|| response.hover_pos()) {
            let hr = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let secs = (hr * duration_secs) as u64;
            let label = format!("{}:{:02}", secs / 60, secs % 60);
            ui.painter().text(
                pos2(pos.x, rect.top() - 6.0),
                Align2::CENTER_BOTTOM,
                label,
                FontId::proportional(11.0),
                tokens.on_surface_variant,
            );
        }
    }

    let painter = ui.painter();
    let track_bg = Color32::from_rgba_unmultiplied(255, 255, 255, 36);
    match bar_style {
        ProgressBarStyle::Pill => {
            let bg_rect = Rect::from_min_max(pos2(rect.left(), cy - 3.0), pos2(rect.right(), cy + 3.0));
            painter.rect_filled(bg_rect, 3.0, track_bg);
            if fill_x > rect.left() + 1.0 {
                let fg_rect = Rect::from_min_max(pos2(rect.left(), cy - 3.0), pos2(fill_x, cy + 3.0));
                painter.rect_filled(fg_rect, 3.0, tokens.primary);
            }
        }
        ProgressBarStyle::Segmented => {
            let segments = 24usize;
            let gap = 3.0_f32;
            let seg_w = ((rect.width() - gap * (segments as f32 - 1.0)) / segments as f32).max(2.0);
            for i in 0..segments {
                let sx = rect.left() + i as f32 * (seg_w + gap);
                let ex = (sx + seg_w).min(rect.right());
                let sr = Rect::from_min_max(pos2(sx, cy - 2.5), pos2(ex, cy + 2.5));
                let col = if sx <= fill_x { tokens.primary } else { track_bg };
                painter.rect_filled(sr, 2.0, col);
            }
        }
        ProgressBarStyle::Flat | ProgressBarStyle::Wavy => {
            painter.line_segment(
                [pos2(rect.left(), cy), pos2(rect.right(), cy)],
                Stroke::new(3.0_f32, track_bg),
            );
            if fill_x > rect.left() + 1.0 {
                if bar_style == ProgressBarStyle::Flat || !playing {
                    painter.line_segment(
                        [pos2(rect.left(), cy), pos2(fill_x, cy)],
                        Stroke::new(3.2_f32, tokens.primary),
                    );
                } else {
                    let amp = (height * 0.16).clamp(2.2, 3.8);
                    let freq = 0.095_f32;
                    let mut pts = Vec::new();
                    let mut x = rect.left();
                    while x < fill_x {
                        let y = cy + ((x - rect.left()) * freq + phase as f32).sin() * amp;
                        pts.push(pos2(x, y));
                        x += 3.5;
                    }
                    let end_y = cy + ((fill_x - rect.left()) * freq + phase as f32).sin() * amp;
                    pts.push(pos2(fill_x, end_y));
                    painter.add(egui::Shape::line(pts, Stroke::new(3.2_f32, tokens.primary)));
                }
            }
        }
    }

    let hovered_or_dragged = response.hovered() || response.dragged();
    match thumb_style {
        ThumbStyle::Dot => {
            let thumb_r = if hovered_or_dragged { 7.0 } else { 5.5 };
            painter.circle_filled(pos2(fill_x, cy), thumb_r, tokens.primary);
        }
        ThumbStyle::Bar => {
            let half_h = if hovered_or_dragged { 8.0 } else { 6.5 };
            let r = Rect::from_center_size(pos2(fill_x, cy), vec2(4.0, half_h * 2.0));
            painter.rect_filled(r, 2.0, tokens.primary);
        }
        ThumbStyle::Pill => {
            let sz = if hovered_or_dragged { vec2(16.0, 9.0) } else { vec2(12.0, 7.0) };
            let r = Rect::from_center_size(pos2(fill_x, cy), sz);
            painter.rect_filled(r, 4.5, tokens.primary);
        }
        ThumbStyle::Hidden => {
            if hovered_or_dragged {
                painter.circle_filled(pos2(fill_x, cy), 6.0, tokens.primary);
            }
        }
    }
    commit_ratio
}

pub fn m3_volume_slider(ui: &mut Ui, value: &mut f32, width: f32, tokens: &ThemeTokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width.max(60.0), 22.0), Sense::click_and_drag());
    let mut changed = false;
    if response.clicked() || response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let next = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            if (next - *value).abs() > f32::EPSILON {
                *value = next;
                changed = true;
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let cy = rect.center().y;
        let fill_x = rect.left() + value.clamp(0.0, 1.0) * rect.width();
        let painter = ui.painter();
        painter.line_segment(
            [pos2(rect.left(), cy), pos2(rect.right(), cy)],
            Stroke::new(4.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
        );
        if fill_x > rect.left() + 1.0 {
            painter.line_segment(
                [pos2(rect.left(), cy), pos2(fill_x, cy)],
                Stroke::new(4.0_f32, tokens.primary),
            );
        }
        let thumb_r = if response.hovered() || response.dragged() {
            7.0
        } else {
            5.5
        };
        painter.circle_filled(pos2(fill_x, cy), thumb_r, tokens.primary);
    }
    changed
}

pub fn paint_icon(painter: &Painter, rect: Rect, kind: IconKind, color: Color32) {
    if HAS_FLUENT_ICONS.load(Ordering::Relaxed) {
        let glyph = match kind {
            IconKind::Home => "\u{E80F}",
            IconKind::Search => "\u{E721}",
            IconKind::Library => "\u{E8F1}",
            IconKind::Download => "\u{E896}",
            IconKind::Check => "\u{E73E}",
            IconKind::Settings => "\u{E713}",
            IconKind::Play => "\u{E768}",
            IconKind::Pause => "\u{E769}",
            IconKind::Next => "\u{E893}",
            IconKind::Prev => "\u{E892}",
            IconKind::Heart => "\u{EB52}",
            IconKind::HeartOutline => "\u{EB51}",
            IconKind::MoreVert => "\u{E712}",
            IconKind::Video => "\u{E714}",
            IconKind::MusicNote => "\u{EC4F}",
            IconKind::Lyrics => "\u{E8D2}",
            IconKind::Queue => "\u{E90B}",
            IconKind::Shuffle => "\u{E8B1}",
            IconKind::Repeat => "\u{E8EE}",
            IconKind::RepeatOne => "\u{E8ED}",
            IconKind::Folder => "\u{E8B7}",
            IconKind::Refresh => "\u{E72C}",
            IconKind::ThumbDown => "\u{E8E0}",
            IconKind::Plus => "\u{E710}",
            IconKind::Playlist => "\u{E8FD}",
            IconKind::Volume => "\u{E767}",
            IconKind::Fullscreen => "\u{E740}",
            IconKind::Close => "\u{E711}",
            IconKind::Back => "\u{E72B}",
            IconKind::Expand => "\u{E70E}",
        };
        let sz = rect.width().min(rect.height()).max(11.0);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::new(sz, FontFamily::Name("icons".into())),
            color,
        );
        return;
    }

    let w = rect.width();
    let h = rect.height();
    let p = |nx: f32, ny: f32| -> Pos2 { pos2(rect.left() + nx * w, rect.top() + ny * h) };
    let sw = (w * 0.105).max(1.5);
    let stroke = Stroke::new(sw, color);

    match kind {
        IconKind::Home => {
            let roof = [p(0.14, 0.48), p(0.50, 0.16), p(0.86, 0.48)];
            painter.add(egui::Shape::line(roof.to_vec(), stroke));
            let body = Rect::from_min_max(p(0.24, 0.46), p(0.76, 0.84));
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Middle);
        }
        IconKind::Search => {
            painter.circle_stroke(p(0.44, 0.44), w * 0.24, stroke);
            painter.line_segment([p(0.62, 0.62), p(0.84, 0.84)], stroke);
        }
        IconKind::Library => {
            painter.line_segment([p(0.20, 0.28), p(0.80, 0.28)], stroke);
            painter.line_segment([p(0.20, 0.50), p(0.80, 0.50)], stroke);
            painter.line_segment([p(0.20, 0.72), p(0.60, 0.72)], stroke);
        }
        IconKind::Download => {
            painter.line_segment([p(0.50, 0.18), p(0.50, 0.66)], stroke);
            painter.add(egui::Shape::line(
                vec![p(0.30, 0.48), p(0.50, 0.68), p(0.70, 0.48)],
                stroke,
            ));
            painter.line_segment([p(0.22, 0.82), p(0.78, 0.82)], stroke);
        }
        IconKind::Check => {
            painter.add(egui::Shape::line(
                vec![p(0.20, 0.52), p(0.42, 0.74), p(0.82, 0.28)],
                stroke,
            ));
        }
        IconKind::Settings => {
            painter.circle_stroke(rect.center(), w * 0.17, stroke);
            painter.circle_stroke(rect.center(), w * 0.34, Stroke::new(sw * 0.85, color));
        }
        IconKind::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.30, 0.20), p(0.82, 0.50), p(0.30, 0.80)],
                color,
                Stroke::NONE,
            ));
        }
        IconKind::Pause => {
            painter.rect_filled(Rect::from_min_max(p(0.26, 0.22), p(0.42, 0.78)), 1.5, color);
            painter.rect_filled(Rect::from_min_max(p(0.58, 0.22), p(0.74, 0.78)), 1.5, color);
        }
        IconKind::Next => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.22, 0.22), p(0.64, 0.50), p(0.22, 0.78)],
                color,
                Stroke::NONE,
            ));
            painter.rect_filled(Rect::from_min_max(p(0.70, 0.22), p(0.80, 0.78)), 1.0, color);
        }
        IconKind::Prev => {
            painter.rect_filled(Rect::from_min_max(p(0.20, 0.22), p(0.30, 0.78)), 1.0, color);
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.78, 0.22), p(0.36, 0.50), p(0.78, 0.78)],
                color,
                Stroke::NONE,
            ));
        }
        IconKind::Heart => {
            painter.circle_filled(p(0.35, 0.38), w * 0.17, color);
            painter.circle_filled(p(0.65, 0.38), w * 0.17, color);
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.19, 0.43), p(0.81, 0.43), p(0.50, 0.82)],
                color,
                Stroke::NONE,
            ));
        }
        IconKind::HeartOutline => {
            painter.add(egui::Shape::line(
                vec![
                    p(0.50, 0.80),
                    p(0.20, 0.48),
                    p(0.24, 0.28),
                    p(0.40, 0.24),
                    p(0.50, 0.36),
                    p(0.60, 0.24),
                    p(0.76, 0.28),
                    p(0.80, 0.48),
                    p(0.50, 0.80),
                ],
                stroke,
            ));
        }
        IconKind::MoreVert => {
            let r = (w * 0.085).max(1.4);
            painter.circle_filled(p(0.50, 0.24), r, color);
            painter.circle_filled(p(0.50, 0.50), r, color);
            painter.circle_filled(p(0.50, 0.76), r, color);
        }
        IconKind::Video => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.14, 0.28), p(0.66, 0.72)),
                3.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.68, 0.42), p(0.88, 0.30), p(0.88, 0.70), p(0.68, 0.58)],
                color,
                Stroke::NONE,
            ));
        }
        IconKind::MusicNote => {
            painter.circle_filled(p(0.36, 0.70), w * 0.13, color);
            painter.line_segment([p(0.47, 0.70), p(0.47, 0.22)], stroke);
            painter.line_segment([p(0.47, 0.22), p(0.74, 0.30)], stroke);
        }
        IconKind::Lyrics => {
            painter.line_segment([p(0.18, 0.28), p(0.78, 0.28)], stroke);
            painter.line_segment([p(0.18, 0.50), p(0.70, 0.50)], stroke);
            painter.line_segment([p(0.18, 0.72), p(0.52, 0.72)], stroke);
        }
        IconKind::Queue => {
            painter.line_segment([p(0.18, 0.30), p(0.68, 0.30)], stroke);
            painter.line_segment([p(0.18, 0.52), p(0.68, 0.52)], stroke);
            painter.line_segment([p(0.18, 0.74), p(0.52, 0.74)], stroke);
            painter.circle_filled(p(0.76, 0.72), w * 0.10, color);
        }
        IconKind::Shuffle => {
            painter.add(egui::Shape::line(vec![p(0.18, 0.30), p(0.46, 0.30), p(0.80, 0.70)], stroke));
            painter.add(egui::Shape::line(vec![p(0.18, 0.70), p(0.46, 0.70), p(0.80, 0.30)], stroke));
        }
        IconKind::Repeat => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.20, 0.30), p(0.80, 0.70)),
                4.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        IconKind::RepeatOne => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.18, 0.28), p(0.82, 0.72)),
                4.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "1",
                FontId::proportional((w * 0.42).max(9.0)),
                color,
            );
        }
        IconKind::Folder => {
            painter.add(egui::Shape::line(
                vec![
                    p(0.16, 0.30),
                    p(0.42, 0.30),
                    p(0.50, 0.38),
                    p(0.84, 0.38),
                    p(0.84, 0.76),
                    p(0.16, 0.76),
                    p(0.16, 0.30),
                ],
                stroke,
            ));
        }
        IconKind::Refresh => {
            painter.circle_stroke(rect.center(), w * 0.30, stroke);
        }
        IconKind::ThumbDown => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.24, 0.24), p(0.68, 0.56)),
                2.5,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(0.56, 0.56), p(0.56, 0.80)], stroke);
        }
        IconKind::Plus => {
            painter.line_segment([p(0.22, 0.50), p(0.78, 0.50)], stroke);
            painter.line_segment([p(0.50, 0.22), p(0.50, 0.78)], stroke);
        }
        IconKind::Playlist => {
            painter.line_segment([p(0.18, 0.30), p(0.66, 0.30)], stroke);
            painter.line_segment([p(0.18, 0.50), p(0.66, 0.50)], stroke);
            painter.line_segment([p(0.18, 0.70), p(0.50, 0.70)], stroke);
            painter.line_segment([p(0.72, 0.58), p(0.72, 0.82)], stroke);
            painter.line_segment([p(0.60, 0.70), p(0.84, 0.70)], stroke);
        }
        IconKind::Volume => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.20, 0.40), p(0.38, 0.40), p(0.56, 0.24), p(0.56, 0.76), p(0.38, 0.60), p(0.20, 0.60)],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([p(0.68, 0.36), p(0.68, 0.64)], stroke);
            painter.line_segment([p(0.80, 0.28), p(0.80, 0.72)], stroke);
        }
        IconKind::Fullscreen => {
            painter.add(egui::Shape::line(vec![p(0.20, 0.40), p(0.20, 0.20), p(0.40, 0.20)], stroke));
            painter.add(egui::Shape::line(vec![p(0.60, 0.20), p(0.80, 0.20), p(0.80, 0.40)], stroke));
            painter.add(egui::Shape::line(vec![p(0.20, 0.60), p(0.20, 0.80), p(0.40, 0.80)], stroke));
            painter.add(egui::Shape::line(vec![p(0.60, 0.80), p(0.80, 0.80), p(0.80, 0.60)], stroke));
        }
        IconKind::Close => {
            painter.line_segment([p(0.24, 0.24), p(0.76, 0.76)], stroke);
            painter.line_segment([p(0.76, 0.24), p(0.24, 0.76)], stroke);
        }
        IconKind::Back => {
            painter.add(egui::Shape::line(
                vec![p(0.52, 0.24), p(0.24, 0.50), p(0.52, 0.76)],
                stroke,
            ));
            painter.line_segment([p(0.26, 0.50), p(0.80, 0.50)], stroke);
        }
        IconKind::Expand => {
            painter.add(egui::Shape::line(
                vec![p(0.24, 0.62), p(0.50, 0.34), p(0.76, 0.62)],
                stroke,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_scrub_interaction;

    #[test]
    fn scrub_drag_emits_zero_seeks_during_preview_and_one_on_release() {
        let mut preview = None;
        let mut seek_calls = 0usize;

        for ptr in [0.25_f32, 0.55_f32, 0.80_f32] {
            let (next_preview, commit) =
                resolve_scrub_interaction(false, true, false, Some(ptr), preview);
            preview = next_preview;
            assert_eq!(preview, Some(ptr));
            assert_eq!(commit, None);
            if commit.is_some() {
                seek_calls += 1;
            }
        }
        assert_eq!(seek_calls, 0);

        // Release frame where pointer_ratio might be None falls back to last preview
        let (next_preview, commit) = resolve_scrub_interaction(false, false, true, None, preview);
        preview = next_preview;
        if commit.is_some() {
            seek_calls += 1;
        }
        assert_eq!(preview, None);
        assert_eq!(commit, Some(0.80));
        assert_eq!(seek_calls, 1);
    }

    #[test]
    fn scrub_small_click_without_drag_commits_once() {
        let mut seek_calls = 0usize;
        let (preview, commit) =
            resolve_scrub_interaction(true, false, false, Some(0.42), None);
        if commit.is_some() {
            seek_calls += 1;
        }
        assert_eq!(preview, None);
        assert_eq!(commit, Some(0.42));
        assert_eq!(seek_calls, 1);
    }

    #[test]
    fn scrub_release_with_clicked_true_never_double_seeks() {
        let mut seek_calls = 0usize;
        let (preview, commit) =
            resolve_scrub_interaction(true, false, true, Some(0.75), Some(0.70));
        if commit.is_some() {
            seek_calls += 1;
        }
        assert_eq!(preview, None);
        assert_eq!(commit, Some(0.75));
        assert_eq!(seek_calls, 1);
    }
}
