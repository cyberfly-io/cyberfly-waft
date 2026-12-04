use std::any::Any;
use std::f64::consts::PI;

use cyberfly_core::QrMatrix;
use waft::{
    App, BlurStyle, Border, BorderRadius, BorderStyle, BoxDecoration, Brightness, Canvas, Color,
    EdgeInsets, FontWeight, IntoWidget, Offset, Paint, PaintingStyle, Rect, Size, Stroke,
    StrokeCap, TextAlign, TextStyle,
};
use waft_foundation::Listener;
use waft_material::{
    Card, CardThemeData, ColorScheme, FloatingActionButtonThemeData, Icons, OutlinedButton,
    ScaffoldMessenger, SnackBar, TextTheme, Theme, ThemeData, ThemeMode,
};
use waft_painting::{
    Alignment, BorderSide, BoxShadow, LinearGradient, RoundedRectangleBorder, draw_arc,
};
use waft_rendering::{CustomPainter, MainAxisSize};
use waft_services::{Clipboard, ClipboardData};
use waft_widgets::{
    BuildContext, Center, Column, Container, CrossAxisAlignment, CustomPaint, Expanded, Icon,
    IconData, MainAxisAlignment, Padding, Row, SizedBox, StatelessWidget, Text, WidgetRef, Wrap,
};

pub const BG_OBSIDIAN: Color = Color::new(0xFF070B14);
pub const SURFACE_CARD: Color = Color::new(0xFF0E1525);
pub const SURFACE_ELEVATED: Color = Color::new(0xFF162035);
pub const ACCENT_CYAN: Color = Color::new(0xFF00E5FF);
pub const ACCENT_INDIGO: Color = Color::new(0xFF818CF8);
pub const STATUS_GREEN: Color = Color::new(0xFF10B981);
pub const STATUS_AMBER: Color = Color::new(0xFFF59E0B);
pub const STATUS_RED: Color = Color::new(0xFFEF4444);
pub const TEXT_MUTED: Color = Color::new(0xFF94A3B8);
pub const BORDER_SUBTLE: Color = Color::new(0xFF23304C);

pub fn with_alpha(color: Color, alpha: i32) -> Color {
    let ch = |c: f64| (c * 255.0).round().clamp(0.0, 255.0) as i32;
    Color::from_argb(alpha, ch(color.r), ch(color.g), ch(color.b))
}

fn rounded_border(radius: f64) -> RoundedRectangleBorder {
    RoundedRectangleBorder::new(BorderSide::NONE, BorderRadius::circular(radius).into())
}

fn cyberfly_text_theme() -> TextTheme {
    TextTheme::new()
        .headline_small(
            TextStyle::new()
                .font_size(24.0)
                .font_weight(FontWeight::W700)
                .letter_spacing(-0.3),
        )
        .title_large(
            TextStyle::new()
                .font_size(20.0)
                .font_weight(FontWeight::W700)
                .letter_spacing(-0.2),
        )
        .title_medium(
            TextStyle::new()
                .font_size(16.0)
                .font_weight(FontWeight::W600),
        )
        .title_small(
            TextStyle::new()
                .font_size(13.0)
                .font_weight(FontWeight::W600)
                .letter_spacing(0.1),
        )
        .body_medium(TextStyle::new().font_size(14.0))
        .label_medium(
            TextStyle::new()
                .font_size(12.0)
                .font_weight(FontWeight::W600),
        )
}

pub fn dark_theme(app: &App) -> ThemeData {
    let scheme = ColorScheme::from_seed(ACCENT_CYAN)
        .brightness(Brightness::Dark)
        .build()
        .with_primary(ACCENT_CYAN)
        .with_on_primary(BG_OBSIDIAN)
        .with_primary_container(Color::new(0xFF0A3950))
        .with_on_primary_container(Color::new(0xFFB5F5FF))
        .with_secondary(ACCENT_INDIGO)
        .with_on_secondary(Color::new(0xFF0F172A))
        .with_secondary_container(Color::new(0xFF232B52))
        .with_on_secondary_container(Color::new(0xFFE0E7FF))
        .with_tertiary(STATUS_GREEN)
        .with_on_tertiary(BG_OBSIDIAN)
        .with_tertiary_container(Color::new(0xFF0D3D30))
        .with_on_tertiary_container(Color::new(0xFFA7F3D0))
        .with_surface(SURFACE_CARD)
        .with_surface_container_lowest(BG_OBSIDIAN)
        .with_surface_container_low(Color::new(0xFF0C1220))
        .with_surface_container(SURFACE_CARD)
        .with_surface_container_high(SURFACE_ELEVATED)
        .with_surface_container_highest(Color::new(0xFF1E2B45))
        .with_on_surface(Color::new(0xFFF1F5F9))
        .with_on_surface_variant(TEXT_MUTED)
        .with_outline(Color::new(0xFF334155))
        .with_outline_variant(BORDER_SUBTLE)
        .with_error(STATUS_RED);

    ThemeData::builder()
        .color_scheme(scheme)
        .text_theme(cyberfly_text_theme())
        .scaffold_background_color(BG_OBSIDIAN)
        .card_color(SURFACE_CARD)
        .card_theme(CardThemeData::new().shape(rounded_border(16.0)))
        .floating_action_button_theme(
            FloatingActionButtonThemeData::new().shape(rounded_border(16.0)),
        )
        .use_material3(true)
        .build(app)
}

pub fn light_theme(app: &App) -> ThemeData {
    let scheme = ColorScheme::from_seed(Color::new(0xFF0284C7))
        .brightness(Brightness::Light)
        .build()
        .with_primary(Color::new(0xFF0284C7))
        .with_on_primary(Color::new(0xFFFFFFFF))
        .with_primary_container(Color::new(0xFFE0F2FE))
        .with_on_primary_container(Color::new(0xFF0C4A6E))
        .with_secondary(Color::new(0xFF4F46E5))
        .with_secondary_container(Color::new(0xFFE0E7FF))
        .with_on_secondary_container(Color::new(0xFF312E81))
        .with_tertiary(Color::new(0xFF059669))
        .with_tertiary_container(Color::new(0xFFD1FAE5))
        .with_on_tertiary_container(Color::new(0xFF065F46))
        .with_surface(Color::new(0xFFFFFFFF))
        .with_surface_container_lowest(Color::new(0xFFFFFFFF))
        .with_surface_container_low(Color::new(0xFFF8FAFC))
        .with_surface_container(Color::new(0xFFF1F5F9))
        .with_surface_container_high(Color::new(0xFFE2E8F0))
        .with_surface_container_highest(Color::new(0xFFCBD5E1))
        .with_outline_variant(Color::new(0xFFDCE4F0));

    ThemeData::builder()
        .color_scheme(scheme)
        .text_theme(cyberfly_text_theme())
        .scaffold_background_color(Color::new(0xFFF4F7FB))
        .card_color(Color::new(0xFFFFFFFF))
        .card_theme(CardThemeData::new().shape(rounded_border(16.0)))
        .floating_action_button_theme(
            FloatingActionButtonThemeData::new().shape(rounded_border(16.0)),
        )
        .use_material3(true)
        .build(app)
}

pub fn resolve_theme_mode(pref: cyberfly_core::ThemePreference) -> ThemeMode {
    match pref {
        cyberfly_core::ThemePreference::Dark => ThemeMode::Dark,
        cyberfly_core::ThemePreference::Light => ThemeMode::Light,
        cyberfly_core::ThemePreference::System => ThemeMode::System,
    }
}

pub fn show_snack(app: &mut App, context: BuildContext, msg: impl Into<String>) {
    ScaffoldMessenger::of(app, context).show_snack_bar(
        app,
        SnackBar::new(Text::new(msg.into())),
        None,
    );
}

pub fn copy_with_snack(app: &mut App, context: BuildContext, value: &str, label: &str) {
    let _ = Clipboard::set_data(app, ClipboardData::new(value));
    show_snack(app, context, format!("Copied {label} to clipboard"));
}

/// Cyber-gradient hero card with soft cyan ambient shadow for top focal modules.
pub fn hero_card(
    icon: IconData,
    title: &str,
    subtitle: Option<&str>,
    badge: Option<WidgetRef>,
    content: WidgetRef,
) -> WidgetRef {
    let mut header_left = vec![
        Text::new(title)
            .style(
                TextStyle::new()
                    .font_size(20.0)
                    .font_weight(FontWeight::W700)
                    .color(Color::new(0xFFF8FAFC)),
            )
            .into_widget(),
    ];
    if let Some(sub) = subtitle {
        header_left.push(
            Text::new(sub)
                .style(
                    TextStyle::new()
                        .font_size(12.5)
                        .color(Color::new(0xFFCBD5E1)),
                )
                .into_widget(),
        );
    }

    let mut top_row_children = vec![
        Expanded::new(
            Row::new()
                .spacing(12.0)
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .children([
                    Container::new()
                        .padding(EdgeInsets::all(10.0))
                        .decoration(
                            BoxDecoration::new()
                                .color(with_alpha(ACCENT_CYAN, 38))
                                .border_radius(BorderRadius::circular(12.0))
                                .border(Border::all(
                                    with_alpha(ACCENT_CYAN, 120),
                                    1.0,
                                    BorderStyle::Solid,
                                    0.0,
                                )),
                        )
                        .child(Icon::new(Some(icon)).size(22.0).color(ACCENT_CYAN))
                        .into_widget(),
                    Expanded::new(
                        Column::new()
                            .cross_axis_alignment(CrossAxisAlignment::Start)
                            .spacing(3.0)
                            .children(header_left),
                    )
                    .into_widget(),
                ]),
        )
        .into_widget(),
    ];
    if let Some(b) = badge {
        top_row_children.push(b);
    }

    Container::new()
        .padding(EdgeInsets::all(20.0))
        .decoration(
            BoxDecoration::new()
                .gradient(
                    LinearGradient::new(vec![
                        Color::new(0xFF0C1A35),
                        Color::new(0xFF112246),
                        Color::new(0xFF1B1740),
                    ])
                    .begin(Alignment::TOP_LEFT)
                    .end(Alignment::BOTTOM_RIGHT),
                )
                .border_radius(BorderRadius::circular(20.0))
                .border(Border::all(
                    with_alpha(ACCENT_CYAN, 100),
                    1.0,
                    BorderStyle::Solid,
                    0.0,
                ))
                .box_shadow(vec![BoxShadow::new(
                    with_alpha(ACCENT_CYAN, 40),
                    Offset::new(0.0, 10.0),
                    28.0,
                    0.0,
                    BlurStyle::Normal,
                )]),
        )
        .child(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(16.0)
                .children([
                    Row::new()
                        .main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .cross_axis_alignment(CrossAxisAlignment::Center)
                        .spacing(10.0)
                        .children(top_row_children)
                        .into_widget(),
                    content,
                ]),
        )
        .into_widget()
}

pub fn section_card(title: &str, subtitle: Option<&str>, content: WidgetRef) -> WidgetRef {
    section_card_styled(None, ACCENT_CYAN, title, subtitle, content)
}

pub fn section_card_icon(
    icon: IconData,
    accent: Color,
    title: &str,
    subtitle: Option<&str>,
    content: WidgetRef,
) -> WidgetRef {
    section_card_styled(Some(icon), accent, title, subtitle, content)
}

fn section_card_styled(
    icon: Option<IconData>,
    accent: Color,
    title: &str,
    subtitle: Option<&str>,
    content: WidgetRef,
) -> WidgetRef {
    let mut title_stack = vec![
        Text::new(title)
            .style(
                TextStyle::new()
                    .font_size(16.0)
                    .font_weight(FontWeight::W600),
            )
            .into_widget(),
    ];
    if let Some(sub) = subtitle {
        title_stack.push(
            Text::new(sub)
                .style(TextStyle::new().font_size(12.0).color(TEXT_MUTED))
                .into_widget(),
        );
    }

    let header: WidgetRef = if let Some(ic) = icon {
        Row::new()
            .spacing(10.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .children([
                Container::new()
                    .padding(EdgeInsets::all(8.0))
                    .decoration(
                        BoxDecoration::new()
                            .color(with_alpha(accent, 34))
                            .border_radius(BorderRadius::circular(10.0))
                            .border(Border::all(
                                with_alpha(accent, 90),
                                1.0,
                                BorderStyle::Solid,
                                0.0,
                            )),
                    )
                    .child(Icon::new(Some(ic)).size(18.0).color(accent))
                    .into_widget(),
                Expanded::new(
                    Column::new()
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(2.0)
                        .children(title_stack),
                )
                .into_widget(),
            ])
            .into_widget()
    } else {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .spacing(4.0)
            .children(title_stack)
            .into_widget()
    };

    Card::outlined()
        .elevation(1.0)
        .child(
            Padding::new(EdgeInsets::all(18.0)).child(
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(14.0)
                    .children([header, content]),
            ),
        )
        .into_widget()
}

pub fn status_badge(label: &str, color: Color) -> WidgetRef {
    Container::new()
        .padding(EdgeInsets::symmetric(10.0, 5.0))
        .decoration(
            BoxDecoration::new()
                .color(with_alpha(color, 36))
                .border_radius(BorderRadius::circular(999.0))
                .border(Border::all(
                    with_alpha(color, 180),
                    1.0,
                    BorderStyle::Solid,
                    0.0,
                )),
        )
        .child(
            Row::new()
                .main_axis_size(MainAxisSize::Min)
                .spacing(6.0)
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .children([
                    Container::new()
                        .width(7.0)
                        .height(7.0)
                        .decoration(
                            BoxDecoration::new()
                                .color(color)
                                .border_radius(BorderRadius::circular(999.0)),
                        )
                        .into_widget(),
                    Text::new(label)
                        .style(
                            TextStyle::new()
                                .font_size(12.0)
                                .font_weight(FontWeight::W600)
                                .color(color),
                        )
                        .into_widget(),
                ]),
        )
        .into_widget()
}

/// Theme-reactive telemetry metric tile.
#[derive(Debug, Clone)]
struct MetricTileWidget {
    label: String,
    value: String,
    accent: Color,
}

impl StatelessWidget for MetricTileWidget {
    fn build(&self, app: &mut App, context: BuildContext) -> WidgetRef {
        let scheme = &Theme::of(app, context).color_scheme;
        let bg = scheme.surface_container();
        let muted = scheme.on_surface_variant();

        Container::new()
            .padding(EdgeInsets::all(14.0))
            .decoration(
                BoxDecoration::new()
                    .color(bg)
                    .border_radius(BorderRadius::circular(14.0))
                    .border(Border::all(
                        with_alpha(self.accent, 75),
                        1.0,
                        BorderStyle::Solid,
                        0.0,
                    )),
            )
            .child(
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(6.0)
                    .children([
                        Container::new()
                            .width(28.0)
                            .height(3.0)
                            .decoration(
                                BoxDecoration::new()
                                    .color(self.accent)
                                    .border_radius(BorderRadius::circular(999.0)),
                            )
                            .into_widget(),
                        Text::new(&self.label)
                            .style(
                                TextStyle::new()
                                    .font_size(11.0)
                                    .font_weight(FontWeight::W600)
                                    .color(muted),
                            )
                            .into_widget(),
                        Text::new(&self.value)
                            .style(
                                TextStyle::new()
                                    .font_size(18.0)
                                    .font_weight(FontWeight::W700)
                                    .color(self.accent),
                            )
                            .into_widget(),
                    ]),
            )
            .into_widget()
    }
}

pub fn metric_tile(label: &str, value: &str, accent: Color) -> WidgetRef {
    MetricTileWidget {
        label: label.to_owned(),
        value: value.to_owned(),
        accent,
    }
    .into_widget()
}

/// Theme-reactive empty state placeholder matching Material 3 gallery guidance.
#[derive(Debug, Clone)]
struct EmptyStateWidget {
    icon: IconData,
    title: String,
    message: String,
}

impl StatelessWidget for EmptyStateWidget {
    fn build(&self, app: &mut App, context: BuildContext) -> WidgetRef {
        let theme = Theme::of(app, context);
        let muted = theme.color_scheme.on_surface_variant();
        let title_style = theme
            .text_theme
            .title_medium
            .clone()
            .unwrap_or_default()
            .color(theme.color_scheme.on_surface());
        let msg_style = theme
            .text_theme
            .body_medium
            .clone()
            .unwrap_or_default()
            .color(muted);

        Center::new()
            .child(
                Padding::new(EdgeInsets::symmetric(20.0, 24.0)).child(
                    Column::new()
                        .main_axis_size(MainAxisSize::Min)
                        .cross_axis_alignment(CrossAxisAlignment::Center)
                        .spacing(8.0)
                        .children([
                            Container::new()
                                .padding(EdgeInsets::all(12.0))
                                .decoration(
                                    BoxDecoration::new()
                                        .color(with_alpha(muted, 24))
                                        .border_radius(BorderRadius::circular(999.0)),
                                )
                                .child(Icon::new(Some(self.icon.clone())).size(32.0).color(muted))
                                .into_widget(),
                            Text::new(&self.title)
                                .style(title_style)
                                .text_align(TextAlign::Center)
                                .into_widget(),
                            Text::new(&self.message)
                                .style(msg_style)
                                .text_align(TextAlign::Center)
                                .into_widget(),
                        ]),
                ),
            )
            .into_widget()
    }
}

pub fn empty_state(icon: IconData, title: &str, message: &str) -> WidgetRef {
    EmptyStateWidget {
        icon,
        title: title.to_owned(),
        message: message.to_owned(),
    }
    .into_widget()
}

/// Stateless copyable row widget carrying its own `BuildContext` for SnackBar feedback.
#[derive(Clone)]
pub struct CopyableRow {
    pub label: String,
    pub value: String,
    pub copy_label: String,
}

impl std::fmt::Debug for CopyableRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CopyableRow")
            .field("label", &self.label)
            .finish()
    }
}

impl StatelessWidget for CopyableRow {
    fn build(&self, app: &mut App, context: BuildContext) -> WidgetRef {
        let scheme = &Theme::of(app, context).color_scheme;
        let bg = scheme.surface_container();
        let border_col = scheme.outline_variant();
        let muted = scheme.on_surface_variant();

        let val = self.value.clone();
        let copy_lbl = self.copy_label.clone();
        let display = if val.trim().is_empty() {
            "—".to_owned()
        } else {
            val.clone()
        };

        Container::new()
            .padding(EdgeInsets::all(12.0))
            .decoration(
                BoxDecoration::new()
                    .color(bg)
                    .border_radius(BorderRadius::circular(12.0))
                    .border(Border::all(border_col, 1.0, BorderStyle::Solid, 0.0)),
            )
            .child(
                Row::new()
                    .spacing(10.0)
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .children([
                        Expanded::new(
                            Column::new()
                                .cross_axis_alignment(CrossAxisAlignment::Start)
                                .spacing(4.0)
                                .children([
                                    Text::new(&self.label)
                                        .style(TextStyle::new().font_size(11.0).color(muted))
                                        .into_widget(),
                                    Text::new(display)
                                        .max_lines(3)
                                        .style(
                                            TextStyle::new()
                                                .font_size(13.0)
                                                .font_family("monospace"),
                                        )
                                        .into_widget(),
                                ]),
                        )
                        .into_widget(),
                        OutlinedButton::new(
                            if val.trim().is_empty() {
                                None
                            } else {
                                Some(Listener::new(move |app| {
                                    copy_with_snack(app, context, &val, &copy_lbl);
                                }))
                            },
                            Some(
                                Row::new().spacing(6.0).children([
                                    Icon::new(Some(Icons::content_copy()))
                                        .size(16.0)
                                        .into_widget(),
                                    Text::new("Copy").into_widget(),
                                ]),
                            ),
                        )
                        .into_widget(),
                    ]),
            )
            .into_widget()
    }
}

pub fn metric_grid(items: Vec<(&str, String, Color)>) -> WidgetRef {
    Wrap::new()
        .spacing(10.0)
        .run_spacing(10.0)
        .children(
            items
                .into_iter()
                .map(|(label, val, color)| {
                    SizedBox::new()
                        .width(158.0)
                        .child(metric_tile(label, &val, color))
                        .into_widget()
                })
                .collect::<Vec<_>>(),
        )
        .into_widget()
}

pub fn short_id(raw: &str) -> String {
    if raw.len() <= 20 {
        return raw.to_owned();
    }
    format!("{}...{}", &raw[..10], &raw[raw.len() - 8..])
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Vector radial ring gauge drawing Direct vs Relay QUIC connection distribution via `CustomPaint`.
#[derive(Debug, Clone, PartialEq)]
pub struct TransportRingGauge {
    pub direct: usize,
    pub relay: usize,
    pub is_online: bool,
    pub size: f64,
}

impl StatelessWidget for TransportRingGauge {
    fn build(&self, _app: &mut App, _context: BuildContext) -> WidgetRef {
        let total = self.direct + self.relay;
        let center_num = if !self.is_online {
            "OFF".to_owned()
        } else {
            total.to_string()
        };
        let sub_lbl = if !self.is_online {
            "offline".to_owned()
        } else if total == 0 {
            "listening".to_owned()
        } else {
            format!("{}% direct", (self.direct * 100) / total)
        };

        Row::new()
            .main_axis_size(MainAxisSize::Min)
            .spacing(14.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .children([
                CustomPaint::new()
                    .size(Size::new(self.size, self.size))
                    .painter(TransportRingPainter {
                        direct: self.direct,
                        relay: self.relay,
                        is_online: self.is_online,
                    })
                    .into_widget(),
                Column::new()
                    .main_axis_size(MainAxisSize::Min)
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(3.0)
                    .children([
                        Text::new(format!("{center_num} Active Paths"))
                            .style(TextStyle::new().font_size(14.0).font_weight(FontWeight::W700))
                            .into_widget(),
                        Text::new(sub_lbl)
                            .style(TextStyle::new().font_size(12.0).color(if !self.is_online {
                                TEXT_MUTED
                            } else if self.direct > 0 {
                                STATUS_GREEN
                            } else {
                                ACCENT_CYAN
                            }))
                            .into_widget(),
                        Text::new(format!("{} Direct  •  {} Relay", self.direct, self.relay))
                            .style(TextStyle::new().font_size(11.0).color(TEXT_MUTED))
                            .into_widget(),
                    ])
                    .into_widget(),
            ])
            .into_widget()
    }
}

struct TransportRingPainter {
    direct: usize,
    relay: usize,
    is_online: bool,
}

fn ring_stroke(color: Color, width: f64) -> Paint {
    Paint {
        color: color.into(),
        style: PaintingStyle::Stroke(Stroke {
            cap: StrokeCap::Round,
            ..Stroke::new(width as f32)
        }),
        ..Paint::default()
    }
}

impl CustomPainter for TransportRingPainter {
    fn paint(&self, _app: &mut App, canvas: &mut Canvas, size: Size) {
        let side = size.width().min(size.height());
        let stroke_w = (side * 0.13).clamp(6.0, 11.0);
        let inset = stroke_w * 0.65;
        let arc_rect = Rect::from_ltwh(inset, inset, side - inset * 2.0, side - inset * 2.0);

        let track_paint = ring_stroke(with_alpha(TEXT_MUTED, 46), stroke_w);
        draw_arc(canvas, arc_rect, 0.0, PI * 2.0, false, &track_paint);

        if !self.is_online {
            return;
        }

        let total = self.direct + self.relay;
        let start = -PI * 0.5;
        if total == 0 {
            let idle_paint = ring_stroke(with_alpha(ACCENT_CYAN, 160), stroke_w);
            draw_arc(canvas, arc_rect, start, PI * 0.65, false, &idle_paint);
            return;
        }

        let direct_sweep = (self.direct as f64 / total as f64) * PI * 2.0;
        if direct_sweep > 0.0 {
            let direct_paint = ring_stroke(STATUS_GREEN, stroke_w);
            draw_arc(canvas, arc_rect, start, direct_sweep, false, &direct_paint);
        }

        let relay_sweep = (self.relay as f64 / total as f64) * PI * 2.0;
        if relay_sweep > 0.0 {
            let relay_paint = ring_stroke(STATUS_AMBER, stroke_w);
            draw_arc(
                canvas,
                arc_rect,
                start + direct_sweep,
                relay_sweep,
                false,
                &relay_paint,
            );
        }
    }

    fn should_repaint(&self, _app: &App, old_delegate: &dyn CustomPainter) -> bool {
        old_delegate
            .as_any()
            .downcast_ref::<TransportRingPainter>()
            .map(|p| p.direct != self.direct || p.relay != self.relay || p.is_online != self.is_online)
            .unwrap_or(true)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Custom vector QR code widget using `cyberfly_core::QrMatrix` and Waft's `CustomPaint`.
#[derive(Debug, Clone)]
pub struct QrCodeWidget {
    pub data: String,
    pub size: f64,
}

impl QrCodeWidget {
    pub fn new(data: impl Into<String>, size: f64) -> Self {
        Self {
            data: data.into(),
            size,
        }
    }
}

impl StatelessWidget for QrCodeWidget {
    fn build(&self, _app: &mut App, _context: BuildContext) -> WidgetRef {
        let matrix = match QrMatrix::encode(&self.data) {
            Ok(m) => m,
            Err(err) => {
                return Text::new(format!("QR unavailable: {err}"))
                    .style(TextStyle::new().color(STATUS_RED))
                    .into_widget();
            }
        };

        Container::new()
            .padding(EdgeInsets::all(12.0))
            .decoration(
                BoxDecoration::new()
                    .color(Color::new(0xFFFFFFFF))
                    .border_radius(BorderRadius::circular(14.0)),
            )
            .child(
                CustomPaint::new()
                    .size(Size::new(self.size, self.size))
                    .painter(QrPainter { matrix }),
            )
            .into_widget()
    }
}

struct QrPainter {
    matrix: QrMatrix,
}

impl CustomPainter for QrPainter {
    fn paint(&self, _app: &mut App, canvas: &mut Canvas, size: Size) {
        let side = size.width().min(size.height());
        let modules = self.matrix.size.max(1);
        let cell = side / modules as f64;

        let mut dark = Paint::default();
        dark.color = Color::new(0xFF0B0E17).into();
        dark.style = PaintingStyle::Fill;

        for row in 0..modules {
            for col in 0..modules {
                if self.matrix.is_dark(row, col) {
                    canvas.draw_rect(
                        Rect::from_ltwh(
                            col as f64 * cell,
                            row as f64 * cell,
                            cell + 0.35,
                            cell + 0.35,
                        ),
                        &dark,
                    );
                }
            }
        }
    }

    fn should_repaint(&self, _app: &App, old_delegate: &dyn CustomPainter) -> bool {
        old_delegate
            .as_any()
            .downcast_ref::<QrPainter>()
            .map(|prev| prev.matrix != self.matrix)
            .unwrap_or(true)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
