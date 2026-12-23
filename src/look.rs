//! The look: a dark theme with colours, sizes and controls in the style of the Codex app.

use std::sync::{Arc, OnceLock};

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Frame,
    Galley, Margin, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
    pos2, vec2,
};
use skrifa::MetadataProvider;

pub const SURFACE: Color32 = Color32::from_rgb(0x18, 0x18, 0x18);
/// The composer, which floats above the surface.
pub const RAISED: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
pub const TEXT: Color32 = Color32::from_rgb(0xDF, 0xDF, 0xDF);
pub const SECONDARY: Color32 = white(0.7);
pub const TERTIARY: Color32 = white(0.5);
pub const BORDER: Color32 = white(0.08);
pub const CARD: Color32 = white(0.03);
pub const HOVER: Color32 = white(0.08);
pub const PRESSED: Color32 = white(0.12);
pub const BLUE: Color32 = Color32::from_rgb(0x33, 0x9C, 0xFF);
/// Blue that's easy to read as text on a dark blue ground.
pub const LIGHT_BLUE: Color32 = Color32::from_rgb(0x7F, 0xC0, 0xFF);
pub const RED: Color32 = Color32::from_rgb(0xFF, 0x67, 0x64);

pub const BODY: f32 = 14.0;
pub const SMALL: f32 = 13.0;

const fn white(opacity: f32) -> Color32 {
    let level = (opacity * 255.0) as u8;
    Color32::from_rgba_premultiplied(level, level, level, level)
}

/// Medium weight, for titles and buttons.
pub fn bold() -> FontFamily {
    family(&BOLD, "bold")
}

/// For text drawn large.
pub fn display() -> FontFamily {
    family(&DISPLAY, "display")
}

/// Sheet music symbols.
pub fn music() -> FontFamily {
    family(&MUSIC, "music")
}

static BOLD: OnceLock<FontFamily> = OnceLock::new();
static DISPLAY: OnceLock<FontFamily> = OnceLock::new();
static MUSIC: OnceLock<FontFamily> = OnceLock::new();

fn family(cell: &OnceLock<FontFamily>, name: &str) -> FontFamily {
    cell.get_or_init(|| FontFamily::Name(name.into())).clone()
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    // Always dark, whatever the system's setting.
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.visuals = egui::Visuals::dark();
        for font in style.text_styles.values_mut() {
            font.size = BODY;
        }
        style.spacing.item_spacing = Vec2::splat(4.0);
        let v = &mut style.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = SURFACE;
        v.selection.bg_fill = BLUE.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.text_cursor.stroke = Stroke::new(1.5, TEXT);
    });
}

/// The Mac's own font if this is a Mac, as Codex uses, or else the bundled one.
fn sans() -> &'static [u8] {
    static BUNDLED: &[u8] = include_bytes!("../assets/fonts/HankenGrotesk.ttf");
    static SANS: OnceLock<&'static [u8]> = OnceLock::new();
    SANS.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return BUNDLED;
        }
        match std::fs::read("/System/Library/Fonts/SFNS.ttf") {
            // It's used until the app quits, so it's never freed.
            Ok(font) if is_usable(&font) => Vec::leak(font),
            _ => BUNDLED,
        }
    })
}

/// Apple may change the file, and egui stops the app if it can't read a font.
fn is_usable(font: &[u8]) -> bool {
    let Ok(font) = skrifa::FontRef::new(font) else {
        return false;
    };
    "Aa0".chars().all(|c| {
        font.charmap()
            .map(c)
            .is_some_and(|glyph| font.outline_glyphs().get(glyph).is_some())
    })
}

fn fonts() -> FontDefinitions {
    static MUSIC: &[u8] = include_bytes!("../assets/fonts/Bravura.otf");
    // The bundled font has no optical sizes and ignores that setting.
    let sans = |weight: f32, optical_size: f32| {
        let coords = VariationCoords::new([(b"wght", weight), (b"opsz", optical_size)]);
        Arc::new(FontData::from_static(sans()).tweak(FontTweak {
            coords,
            ..Default::default()
        }))
    };
    let mut fonts = FontDefinitions::default();
    // Cut for slightly larger text than it's used for, which sets it as tightly as other Mac apps.
    fonts.font_data.insert("sans".into(), sans(420.0, 22.0));
    fonts.font_data.insert("bold".into(), sans(560.0, 22.0));
    fonts.font_data.insert("display".into(), sans(560.0, 48.0));
    fonts
        .font_data
        .insert("music".into(), Arc::new(FontData::from_static(MUSIC)));
    // Bravura draws sharps and flats for a staff: small, and centred on the baseline.
    let signs = FontData::from_static(MUSIC).tweak(FontTweak {
        scale: 1.2,
        y_offset_factor: -0.28,
        ..Default::default()
    });
    fonts.font_data.insert("signs".into(), Arc::new(signs));
    // Sharp and flat signs missing from the text font come from the music font. The built-in fonts
    // stay as fallbacks, for titles in other scripts.
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    let with = |first: &str| {
        [
            vec![first.to_owned(), "signs".to_owned()],
            fallbacks.clone(),
        ]
        .concat()
    };
    fonts
        .families
        .insert(FontFamily::Proportional, with("sans"));
    fonts.families.insert(bold(), with("bold"));
    fonts.families.insert(display(), with("display"));
    fonts.families.insert(music(), vec!["music".to_owned()]);
    fonts
}

/// One line of text, cut short with an ellipsis if it's wider than `width`.
pub fn line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// Text that fades from dim to bright in a wave moving along it, to show that work is going on.
pub fn shimmer(ui: &Ui, text: &str) -> LayoutJob {
    const WIDTH: f32 = 6.0;
    let length = text.chars().count() as f32;
    let wave = (ui.input(|i| i.time) as f32 * 0.6).fract() * (length + 4.0 * WIDTH) - 2.0 * WIDTH;
    let mut job = LayoutJob::default();
    for (i, c) in text.chars().enumerate() {
        let near = (1.0 - (i as f32 - wave).abs() / WIDTH).max(0.0);
        let color = white(0.45 + 0.5 * near);
        let format = TextFormat::simple(FontId::proportional(BODY), color);
        job.append(c.encode_utf8(&mut [0; 4]), 0.0, format);
    }
    job
}

/// A thinly outlined box.
pub fn card() -> Frame {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(20))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Light, for the main thing to do.
    Primary,
    /// Only text until it's pointed at.
    Quiet,
    /// Blue while it's on.
    Toggle(bool),
}

/// A rounded button with an icon and a label.
pub fn pill(ui: &mut Ui, icon: Icon, label: &str, kind: Kind) -> Response {
    let color = match kind {
        Kind::Primary => SURFACE,
        Kind::Toggle(true) => LIGHT_BLUE,
        Kind::Quiet | Kind::Toggle(false) => SECONDARY,
    };
    let text = line(ui, label, FontId::new(SMALL, bold()), color, f32::INFINITY);
    let size = vec2(text.size().x + 42.0, 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| match kind {
        Kind::Toggle(on) => WidgetInfo::selected(egui::Role::Button, true, on, label),
        _ => WidgetInfo::labeled(egui::Role::Button, true, label),
    });
    let fill = match kind {
        Kind::Primary if response.hovered() => TEXT,
        Kind::Primary => Color32::WHITE,
        Kind::Toggle(true) => BLUE.gamma_multiply(if response.hovered() { 0.3 } else { 0.2 }),
        Kind::Quiet | Kind::Toggle(false) => tint(&response),
    };
    ui.painter().rect_filled(rect, 15, fill);
    focus_ring(ui, &response, rect, 15);
    icon.paint(
        ui.painter(),
        pos2(rect.left() + 19.0, rect.center().y),
        color,
    );
    let at = pos2(rect.left() + 31.0, rect.center().y - text.size().y / 2.0);
    ui.painter().galley(at, text, color);
    response
}

/// A round light button with only an icon. `label` is for screen readers and the tooltip.
pub fn round(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), sense);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let (fill, color) = match enabled {
        true if response.hovered() => (TEXT, SURFACE),
        true => (Color32::WHITE, SURFACE),
        false => (white(0.16), TERTIARY),
    };
    ui.painter().circle_filled(rect.center(), 15.0, fill);
    focus_ring(ui, &response, rect, 15);
    icon.paint(ui.painter(), rect.center(), color);
    response.on_hover_text(label)
}

fn tint(response: &Response) -> Color32 {
    if response.is_pointer_button_down_on() {
        PRESSED
    } else if response.hovered() {
        HOVER
    } else {
        Color32::TRANSPARENT
    }
}

/// Shows which control the keyboard is on.
fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0, BLUE);
        ui.painter()
            .rect_stroke(rect, radius, stroke, StrokeKind::Outside);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Plus,
    Send,
    Stop,
    Play,
    Metronome,
    Save,
    Folder,
    Song,
}

impl Icon {
    /// Draws the icon, 16 points wide, around `center`.
    pub fn paint(self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = Stroke::new(1.4, color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let path = |points: &[(f32, f32)]| {
            let points = points.iter().map(|&(x, y)| at(x, y)).collect();
            painter.add(egui::Shape::line(points, stroke));
        };
        match self {
            Icon::Plus => {
                path(&[(-5.0, 0.0), (5.0, 0.0)]);
                path(&[(0.0, -5.0), (0.0, 5.0)]);
            }
            Icon::Send => {
                let stroke = Stroke::new(1.8, color);
                painter.line_segment([at(0.0, 5.5), at(0.0, -5.0)], stroke);
                let head = vec![at(-4.5, -0.8), at(0.0, -5.3), at(4.5, -0.8)];
                painter.add(egui::Shape::line(head, stroke));
            }
            Icon::Stop => {
                painter.rect_filled(Rect::from_center_size(center, Vec2::splat(9.0)), 2, color);
            }
            Icon::Play => {
                // Its middle looks further left than it is.
                let corners = vec![at(-3.5, -5.5), at(6.0, 0.0), at(-3.5, 5.5)];
                painter.add(egui::Shape::convex_polygon(corners, color, Stroke::NONE));
            }
            Icon::Metronome => {
                path(&[
                    (-2.2, -6.0),
                    (2.2, -6.0),
                    (4.8, 6.0),
                    (-4.8, 6.0),
                    (-2.2, -6.0),
                ]);
                path(&[(0.0, 3.0), (5.0, -4.5)]);
                path(&[(-4.0, 3.0), (4.0, 3.0)]);
            }
            Icon::Save => {
                path(&[(0.0, -6.0), (0.0, 2.5)]);
                path(&[(-3.5, -1.0), (0.0, 2.5), (3.5, -1.0)]);
                path(&[(-5.5, 3.0), (-5.5, 5.5), (5.5, 5.5), (5.5, 3.0)]);
            }
            Icon::Folder => path(&[
                (-6.0, 5.0),
                (-6.0, -5.0),
                (-1.5, -5.0),
                (0.0, -3.0),
                (6.0, -3.0),
                (6.0, 5.0),
                (-6.0, 5.0),
            ]),
            Icon::Song => {
                path(&[(-2.4, 4.0), (-2.4, -5.0), (5.0, -6.2), (5.0, 2.8)]);
                painter.circle_stroke(at(-4.2, 4.0), 1.8, stroke);
                painter.circle_stroke(at(3.2, 2.8), 1.8, stroke);
            }
        }
    }
}
