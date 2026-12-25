//! Small self-drawn widgets and painting helpers.
//!
//! Everything here is deliberately independent of application state: callers
//! pass plain values and receive a [`Response`] to react to.

use std::time::Duration;

use camera_app::ToastKind;
use camera_core::VideoFormat;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::theme::*;

/// Line icons drawn with the painter (no icon font, no emoji).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Camera,
    Dot,
    Stop,
    Folder,
    Refresh,
    Close,
    Image,
    Warning,
}

/// Paints `icon` centred inside `rect`.
pub fn paint_icon(painter: &egui::Painter, icon: Icon, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width();
    let h = rect.height();
    let s = Stroke::new((w * 0.11).clamp(1.4, 2.2), color);
    match icon {
        Icon::Dot => {
            painter.circle_filled(c, w.min(h) * 0.28, color);
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_center_size(c, Vec2::splat(w.min(h) * 0.52)),
                CornerRadius::same(2),
                color,
            );
        }
        Icon::Close => {
            let r = w * 0.28;
            painter.line_segment([c + Vec2::new(-r, -r), c + Vec2::new(r, r)], s);
            painter.line_segment([c + Vec2::new(-r, r), c + Vec2::new(r, -r)], s);
        }
        Icon::Camera => {
            let body =
                Rect::from_center_size(c + Vec2::new(0.0, h * 0.07), Vec2::new(w * 0.86, h * 0.60));
            painter.rect_stroke(body, CornerRadius::same(3), s, StrokeKind::Inside);
            let bump = Rect::from_min_size(
                Pos2::new(c.x - w * 0.16, body.top() - h * 0.13),
                Vec2::new(w * 0.32, h * 0.16),
            );
            painter.rect_filled(bump, CornerRadius::same(2), color);
            painter.circle_stroke(body.center(), w * 0.19, s);
            painter.circle_filled(body.center(), w * 0.06, color);
        }
        Icon::Folder => {
            let tab = Rect::from_min_size(
                Pos2::new(rect.left() + w * 0.08, rect.top() + h * 0.18),
                Vec2::new(w * 0.36, h * 0.16),
            );
            painter.rect_filled(tab, CornerRadius::same(2), color);
            let body = Rect::from_min_size(
                Pos2::new(rect.left() + w * 0.08, rect.top() + h * 0.28),
                Vec2::new(w * 0.84, h * 0.54),
            );
            painter.rect_stroke(body, CornerRadius::same(3), s, StrokeKind::Inside);
        }
        Icon::Refresh => {
            let r = w * 0.34;
            let start = -2.3f32;
            let end = 2.4f32;
            let mut pts = Vec::new();
            for i in 0..=22 {
                let a = start + (end - start) * i as f32 / 22.0;
                pts.push(c + Vec2::new(a.cos(), a.sin()) * r);
            }
            let tip = *pts.last().unwrap();
            let dir = (tip - pts[pts.len() - 3]).normalized();
            let normal = Vec2::new(-dir.y, dir.x);
            let back = tip - dir * (w * 0.22);
            painter.add(egui::Shape::line(pts, s));
            painter.line_segment([tip, back + normal * (w * 0.16)], s);
            painter.line_segment([tip, back - normal * (w * 0.16)], s);
        }
        Icon::Image => {
            let frame = rect.shrink(w * 0.10);
            painter.rect_stroke(frame, CornerRadius::same(3), s, StrokeKind::Inside);
            painter.circle_filled(
                Pos2::new(
                    frame.left() + frame.width() * 0.3,
                    frame.top() + frame.height() * 0.32,
                ),
                w * 0.07,
                color,
            );
            painter.add(egui::Shape::line(
                vec![
                    Pos2::new(
                        frame.left() + frame.width() * 0.10,
                        frame.bottom() - frame.height() * 0.16,
                    ),
                    Pos2::new(
                        frame.left() + frame.width() * 0.40,
                        frame.top() + frame.height() * 0.52,
                    ),
                    Pos2::new(
                        frame.left() + frame.width() * 0.58,
                        frame.top() + frame.height() * 0.68,
                    ),
                    Pos2::new(
                        frame.left() + frame.width() * 0.74,
                        frame.top() + frame.height() * 0.44,
                    ),
                    Pos2::new(
                        frame.right() - frame.width() * 0.08,
                        frame.bottom() - frame.height() * 0.16,
                    ),
                ],
                s,
            ));
        }
        Icon::Warning => {
            let top = Pos2::new(c.x, rect.top() + h * 0.12);
            let left = Pos2::new(rect.left() + w * 0.10, rect.bottom() - h * 0.14);
            let right = Pos2::new(rect.right() - w * 0.10, rect.bottom() - h * 0.14);
            painter.add(egui::Shape::line(vec![top, right, left, top], s));
            painter.line_segment(
                [
                    Pos2::new(c.x, rect.top() + h * 0.42),
                    Pos2::new(c.x, rect.top() + h * 0.64),
                ],
                s,
            );
            painter.circle_filled(Pos2::new(c.x, rect.top() + h * 0.77), w * 0.055, color);
        }
    }
}

/// A pill-shaped button with an optional icon and keyboard keycap. The fill
/// and stroke are caller-controlled so primary, danger and secondary actions
/// share one geometry.
pub struct PillButton<'a> {
    text: &'a str,
    icon: Option<Icon>,
    keycap: Option<&'a str>,
    width: f32,
    height: f32,
    fill: Color32,
    hover_fill: Color32,
    pressed_fill: Color32,
    stroke: Stroke,
    text_color: Color32,
    font_size: f32,
}

impl<'a> PillButton<'a> {
    pub fn new(text: &'a str, width: f32, height: f32, fill: Color32, text_color: Color32) -> Self {
        Self {
            text,
            icon: None,
            keycap: None,
            width,
            height,
            fill,
            hover_fill: lighten(fill, 0.10),
            pressed_fill: darken(fill, 0.08),
            stroke: Stroke::NONE,
            text_color,
            font_size: 14.0,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn keycap(mut self, key: &'a str) -> Self {
        self.keycap = Some(key);
        self
    }

    pub fn stroke(mut self, stroke: Stroke) -> Self {
        self.stroke = stroke;
        self
    }

    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = size;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let enabled = ui.is_enabled();
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(self.width, self.height), sense);
        let resp = if enabled {
            resp.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            resp
        };
        let painter = ui.painter();
        let (fill, text_color) = if !enabled {
            (Color32::from_rgb(0x1E, 0x24, 0x2B), MUTED)
        } else if resp.is_pointer_button_down_on() {
            (self.pressed_fill, self.text_color)
        } else if resp.hovered() {
            (self.hover_fill, self.text_color)
        } else {
            (self.fill, self.text_color)
        };
        let radius = CornerRadius::same((self.height * 0.28).min(12.0).round() as u8);
        painter.rect_filled(rect, radius, fill);
        if !enabled {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(1.0_f32, BORDER),
                StrokeKind::Inside,
            );
        } else if self.stroke.width > 0.0 {
            painter.rect_stroke(rect, radius, self.stroke, StrokeKind::Inside);
        }

        let font = FontId::proportional(self.font_size);
        let galley = painter.layout_no_wrap(self.text.to_owned(), font, text_color);
        let icon_w = if self.icon.is_some() { 16.0 + 7.0 } else { 0.0 };
        let key_layout = self.keycap.map(|key| {
            let g = painter.layout_no_wrap(key.to_owned(), FontId::proportional(11.0), MUTED);
            let w = 22.0f32.max(g.size().x + 10.0);
            (g, w)
        });
        let key_w = key_layout.as_ref().map(|(_, w)| 8.0 + *w).unwrap_or(0.0);
        let content_w = icon_w + galley.size().x + key_w;
        let mut x = rect.center().x - content_w / 2.0;
        let cy = rect.center().y;
        if let Some(icon) = self.icon {
            let icon_rect = Rect::from_center_size(Pos2::new(x + 8.0, cy), Vec2::splat(16.0));
            paint_icon(painter, icon, icon_rect, text_color);
            x += 16.0 + 7.0;
        }
        painter.galley(
            Pos2::new(x, cy - galley.size().y / 2.0),
            galley.clone(),
            text_color,
        );
        x += galley.size().x;
        if let Some((g, kw)) = key_layout {
            x += 8.0;
            let kr = Rect::from_min_size(Pos2::new(x, cy - 9.0), Vec2::new(kw, 18.0));
            painter.rect_filled(kr, CornerRadius::same(4), BG);
            painter.rect_stroke(
                kr,
                CornerRadius::same(4),
                Stroke::new(1.0_f32, if enabled { BORDER_STRONG } else { BORDER }),
                StrokeKind::Inside,
            );
            painter.galley(
                Pos2::new(
                    kr.center().x - g.size().x / 2.0,
                    kr.center().y - g.size().y / 2.0,
                ),
                g,
                MUTED,
            );
        }
        resp
    }
}

/// A small status capsule with a coloured dot and label.
pub fn status_pill(
    ui: &mut Ui,
    text: &str,
    dot: Color32,
    text_color: Color32,
    bg: Color32,
) -> Response {
    let font = FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, text_color);
    let w = 10.0 + 8.0 + 6.0 + galley.size().x + 12.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(13), bg);
    painter.circle_filled(Pos2::new(rect.left() + 14.0, rect.center().y), 4.0, dot);
    painter.galley(
        Pos2::new(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0),
        galley,
        text_color,
    );
    resp
}

/// Animated toggle switch (38×22 hit area). Returns the click response; the
/// caller flips its own state.
pub fn toggle_switch(ui: &mut Ui, on: bool, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), sense);
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    let t = ui.ctx().animate_bool_responsive(resp.id.with("knob"), on);
    let painter = ui.painter();
    let track = rect.shrink2(Vec2::new(0.0, 1.0));
    let track_color = if enabled {
        mix(Color32::from_rgb(0x2A, 0x33, 0x3D), AMBER, t)
    } else {
        Color32::from_rgb(0x22, 0x29, 0x30)
    };
    painter.rect_filled(track, CornerRadius::same(10), track_color);
    if enabled && resp.hovered() {
        painter.rect_stroke(
            track,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, lighten(track_color, 0.30)),
            StrokeKind::Inside,
        );
    }
    let knob_x = track.left() + 11.0 + t * (track.width() - 22.0);
    painter.circle_filled(
        Pos2::new(knob_x, track.center().y),
        8.0,
        if enabled {
            Color32::from_rgb(0xF4, 0xF7, 0xFA)
        } else {
            MUTED
        },
    );
    resp
}

/// 3×3 anchor picker. Returns the newly clicked anchor, if any.
pub fn anchor_grid(
    ui: &mut Ui,
    current: camera_core::Anchor,
    enabled: bool,
) -> Option<camera_core::Anchor> {
    use camera_core::Anchor;
    let cell = 26.0;
    let gap = 6.0;
    let size = cell * 3.0 + gap * 2.0;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), sense);
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    let hover_pos = resp.hover_pos();
    let clicked = resp.clicked();
    let mut result = None;
    let painter = ui.painter();
    for row in 0..3 {
        for col in 0..3 {
            let anchor = Anchor::from_index(row * 3 + col);
            let min = rect.min + Vec2::new(col as f32 * (cell + gap), row as f32 * (cell + gap));
            let r = Rect::from_min_size(min, Vec2::splat(cell));
            let selected = anchor == current;
            let hovered = enabled && hover_pos.is_some_and(|p| r.contains(p));
            let fill = if selected {
                if enabled {
                    AMBER
                } else {
                    mix(AMBER, CARD, 0.5)
                }
            } else if hovered {
                Color32::from_rgb(0x2A, 0x33, 0x3D)
            } else {
                CARD
            };
            painter.rect_filled(r, CornerRadius::same(6), fill);
            painter.rect_stroke(
                r,
                CornerRadius::same(6),
                Stroke::new(
                    1.0_f32,
                    if selected {
                        AMBER
                    } else if hovered {
                        BORDER_STRONG
                    } else {
                        BORDER
                    },
                ),
                StrokeKind::Inside,
            );
            if selected {
                painter.circle_filled(r.center(), 3.5, DARK_TEXT);
            } else {
                painter.circle_filled(
                    r.center(),
                    2.5,
                    if enabled {
                        BORDER_STRONG
                    } else {
                        Color32::from_rgb(0x33, 0x3D, 0x48)
                    },
                );
            }
            if clicked && hovered {
                result = Some(anchor);
            }
        }
    }
    result
}

/// A rounded card surface with consistent padding.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    let inner = (width - 24.0).max(40.0);
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(inner);
            ui.set_max_width(inner);
            add(ui)
        })
        .inner
}

/// Small section heading used inside cards.
pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(12.0).color(MUTED).strong());
}

/// Thin horizontal rule.
pub fn hsep(ui: &mut Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, BORDER),
    );
}

/// Full-width segmented control. Each option has an enabled flag so a single
/// unavailable choice (e.g. H.265 without libx265) can be disabled in place.
/// Returns the newly clicked option index.
pub fn segmented(
    ui: &mut Ui,
    id: &str,
    labels: &[&str],
    option_enabled: &[bool],
    selected: Option<usize>,
    enabled: bool,
) -> Option<usize> {
    let n = labels.len();
    if n == 0 {
        return None;
    }
    let gap = 4.0;
    let total_w = ui.available_width();
    let w = ((total_w - gap * (n as f32 - 1.0)) / n as f32).max(40.0);
    let mut result = None;
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (i, label) in labels.iter().enumerate() {
                let opt_enabled = enabled && option_enabled.get(i).copied().unwrap_or(true);
                let sense = if opt_enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), sense);
                let resp = if opt_enabled {
                    resp.on_hover_cursor(CursorIcon::PointingHand)
                } else {
                    resp
                };
                let is_selected = selected == Some(i);
                let painter = ui.painter();
                let fill = if is_selected {
                    if opt_enabled {
                        AMBER
                    } else {
                        mix(AMBER, CARD, 0.55)
                    }
                } else if resp.hovered() && opt_enabled {
                    CARD_HOVER
                } else {
                    BG
                };
                let text_color = if is_selected {
                    if opt_enabled {
                        DARK_TEXT
                    } else {
                        MUTED
                    }
                } else if opt_enabled {
                    TEXT
                } else {
                    FAINT
                };
                painter.rect_filled(rect, CornerRadius::same(7), fill);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(7),
                    Stroke::new(
                        1.0_f32,
                        if is_selected && opt_enabled {
                            AMBER
                        } else {
                            BORDER
                        },
                    ),
                    StrokeKind::Inside,
                );
                let galley = painter.layout_no_wrap(
                    (*label).to_owned(),
                    FontId::proportional(13.0),
                    text_color,
                );
                painter.galley(rect.center() - galley.size() / 2.0, galley, text_color);
                if opt_enabled && resp.clicked() && !is_selected {
                    result = Some(i);
                }
            }
        });
    });
    result
}

/// One row in the supported-format list.
pub fn format_row(ui: &mut Ui, format: &VideoFormat, current: bool, enabled: bool) -> Response {
    let width = ui.available_width();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), sense);
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    let painter = ui.painter();
    if current {
        painter.rect_filled(
            rect,
            CornerRadius::same(7),
            Color32::from_rgb(0x2A, 0x24, 0x16),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.0_f32, mix(AMBER, CARD, 0.25)),
            StrokeKind::Inside,
        );
    } else if resp.hovered() && enabled {
        painter.rect_filled(rect, CornerRadius::same(7), CARD_HOVER);
    }
    let text_color = if current {
        Color32::from_rgb(0xFF, 0xD9, 0x9A)
    } else if enabled {
        TEXT
    } else {
        MUTED
    };
    let left = format!("{} · {} fps", format.resolution_label(), format.fps);
    let galley = painter.layout_no_wrap(left, FontId::proportional(13.0), text_color);
    painter.galley(
        Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0),
        galley,
        text_color,
    );
    // Pixel-format badge on the right.
    let badge_text = format.pixel_format.label().to_owned();
    let badge = painter.layout_no_wrap(
        badge_text,
        FontId::proportional(11.0),
        if current { AMBER } else { MUTED },
    );
    let badge_w = badge.size().x + 14.0;
    let badge_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 8.0 - badge_w / 2.0, rect.center().y),
        Vec2::new(badge_w, 20.0),
    );
    painter.rect_filled(badge_rect, CornerRadius::same(5), BG);
    painter.rect_stroke(
        badge_rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, if current { mix(AMBER, BG, 0.5) } else { BORDER }),
        StrokeKind::Inside,
    );
    painter.galley(
        Pos2::new(
            badge_rect.center().x - badge.size().x / 2.0,
            badge_rect.center().y - badge.size().y / 2.0,
        ),
        badge,
        if current { AMBER } else { MUTED },
    );
    resp
}

/// Rotating arc spinner that requests a repaint while visible.
pub fn spinner(ui: &mut Ui, radius: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(radius * 2.0 + 4.0), Sense::hover());
    let time = ui.input(|i| i.time);
    paint_spinner(ui.painter(), rect.center(), radius, time, AMBER);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(16));
}

/// Stateless variant used by the preview overlay and shutdown mask.
pub fn paint_spinner(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    time: f64,
    color: Color32,
) {
    let start = (time as f32) * 4.5;
    let sweep = std::f32::consts::TAU * 0.72;
    let segments = 28;
    let mut points = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let a = start + sweep * (i as f32 / segments as f32);
        points.push(center + Vec2::new(a.cos(), a.sin()) * radius);
    }
    painter.add(egui::Shape::line(points, Stroke::new(3.0_f32, color)));
}

/// Colour associated with each toast category.
pub fn toast_color(kind: ToastKind) -> Color32 {
    match kind {
        ToastKind::Success => GREEN,
        ToastKind::Info => INFO,
        ToastKind::Warning => AMBER,
        ToastKind::Error => RED,
    }
}

/// Formats a duration as `MM:SS` (or `H:MM:SS` past one hour).
pub fn format_clock(duration: Duration) -> String {
    let total = duration.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Human-readable byte size with binary units.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Shortens a long path or label in the middle so both ends stay visible.
pub fn ellipsize_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    if max_chars < 5 {
        return chars.into_iter().take(max_chars).collect();
    }
    let keep = max_chars - 1;
    let head = keep / 2;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}
