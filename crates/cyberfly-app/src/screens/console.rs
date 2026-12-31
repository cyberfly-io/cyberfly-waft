use std::rc::Rc;

use cyberfly_core::models::LogLevel;
use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, IntoWidget,
    TextEditingControllerLeaf, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    FilterChip, IconButton, Icons, InputDecoration, OutlineInputBorder, TextButton, TextField,
    Theme,
};
use waft_widgets::{
    BuildContext, Column, Container, CrossAxisAlignment, Expanded, Icon, Row, State, StateData,
    StatefulWidget, Text, TextEditingController, WidgetRef, Wrap, state_accessors,
};

use crate::screens::page_scroll;
use crate::state::{CyberflyAppState, clear_logs_action, sync_embedded_snapshot};
use crate::theme::{
    ACCENT_CYAN, STATUS_AMBER, STATUS_GREEN, STATUS_RED, empty_state, section_card_icon,
    status_badge,
};

#[derive(Debug, Clone)]
pub struct ConsoleScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for ConsoleScreen {
    type State = ConsoleScreenState;

    fn create_state(&self) -> Self::State {
        ConsoleScreenState {
            state: StateData::new(),
            search_ctrl: None,
        }
    }
}

pub struct ConsoleScreenState {
    state: StateData<ConsoleScreen>,
    search_ctrl: Option<Ref<TextEditingController>>,
}

impl State for ConsoleScreenState {
    type Widget = ConsoleScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let s = TextEditingController::new(app);
        app.get_mut(self).search_ctrl = Some(s);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        if let Some(ctrl) = app.get_mut(self).search_ctrl.take() {
            ctrl.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        let search_ctrl = app.get(self).search_ctrl.clone().expect("search");
        let query = search_ctrl.text_value(app).trim().to_ascii_lowercase();
        let scheme = &Theme::of(app, context).color_scheme;
        let row_bg = scheme.surface_container();
        let row_border = scheme.outline_variant();
        let muted = scheme.on_surface_variant();

        let level_chip = |label: &'static str, target: Option<LogLevel>| {
            let active = snap.log_filter_level == target;
            let e = entity.clone();
            FilterChip::new(
                Text::new(label),
                Some(Rc::new(move |app: &mut App, _sel: bool| {
                    app.update(&e, |s, cx| {
                        s.log_filter_level = target;
                        cx.notify();
                    });
                })),
            )
            .selected(active)
            .into_widget()
        };

        let controls = Wrap::new()
            .spacing(6.0)
            .run_spacing(6.0)
            .cross_axis_alignment(waft_widgets::WrapCrossAlignment::Center)
            .children([
                Wrap::new()
                    .spacing(6.0)
                    .run_spacing(6.0)
                    .children([
                        level_chip("ALL", None),
                        level_chip("ERROR", Some(LogLevel::Error)),
                        level_chip("WARN", Some(LogLevel::Warn)),
                        level_chip("INFO", Some(LogLevel::Info)),
                        level_chip("DEBUG", Some(LogLevel::Debug)),
                    ])
                    .into_widget(),
                Row::new()
                    .main_axis_size(waft::MainAxisSize::Min)
                    .spacing(4.0)
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .children([
                        IconButton::new(
                            Some(Listener::new({
                                let e = entity.clone();
                                move |app| sync_embedded_snapshot(app, &e)
                            })),
                            Icon::new(Some(Icons::refresh())),
                        )
                        .tooltip("Refresh logs")
                        .into_widget(),
                        TextButton::new(
                            Some(Listener::new({
                                let e = entity.clone();
                                move |app| clear_logs_action(app, &e)
                            })),
                            Some(
                                Row::new()
                                    .main_axis_size(waft::MainAxisSize::Min)
                                    .spacing(4.0)
                                    .children([
                                        Icon::new(Some(Icons::delete()))
                                            .size(16.0)
                                            .into_widget(),
                                        Text::new("Clear").into_widget(),
                                    ]),
                            ),
                        )
                        .into_widget(),
                    ])
                    .into_widget(),
            ])
            .into_widget();

        let filtered: Vec<_> = snap
            .logs
            .iter()
            .rev()
            .filter(|entry| {
                snap.log_filter_level
                    .map(|lvl| entry.level == lvl)
                    .unwrap_or(true)
            })
            .filter(|entry| {
                if query.is_empty() {
                    true
                } else {
                    entry.message.to_ascii_lowercase().contains(&query)
                }
            })
            .take(120)
            .collect();

        let log_rows: Vec<WidgetRef> = if filtered.is_empty() {
            vec![empty_state(
                Icons::terminal(),
                "No Matching Log Events",
                "Adjust your severity FilterChip or start the node to stream live endpoint telemetry.",
            )]
        } else {
            filtered
                .into_iter()
                .map(|entry| {
                    let badge_color = match entry.level {
                        LogLevel::Error => STATUS_RED,
                        LogLevel::Warn => STATUS_AMBER,
                        LogLevel::Info => STATUS_GREEN,
                        LogLevel::Debug => ACCENT_CYAN,
                    };
                    let ts = chrono::DateTime::from_timestamp_millis(entry.timestamp_ms)
                        .map(|d| d.format("%H:%M:%S").to_string())
                        .unwrap_or_else(|| "--:--:--".to_owned());

                    Container::new()
                        .padding(EdgeInsets::all(10.0))
                        .decoration(
                            BoxDecoration::new()
                                .color(row_bg)
                                .border_radius(BorderRadius::circular(10.0))
                                .border(Border::all(
                                    row_border,
                                    1.0,
                                    BorderStyle::Solid,
                                    0.0,
                                )),
                        )
                        .child(
                            Row::new()
                                .spacing(8.0)
                                .cross_axis_alignment(CrossAxisAlignment::Center)
                                .children([
                                    status_badge(entry.level.as_str(), badge_color),
                                    Text::new(ts)
                                        .style(
                                            TextStyle::new()
                                                .font_family("monospace")
                                                .font_size(11.0)
                                                .color(muted),
                                        )
                                        .into_widget(),
                                    Expanded::new(
                                        Text::new(&entry.message)
                                            .max_lines(3)
                                            .style(
                                                TextStyle::new()
                                                    .font_family("monospace")
                                                    .font_size(12.0),
                                            ),
                                    )
                                    .into_widget(),
                                ]),
                        )
                        .into_widget()
                })
                .collect()
        };

        let console_card = section_card_icon(
            Icons::terminal(),
            ACCENT_CYAN,
            &format!("Node Console Logs ({})", snap.logs.len()),
            Some("Live tracing & Iroh 1.6 endpoint telemetry"),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children(
                    [
                        vec![
                            controls,
                            TextField::new()
                                .controller(search_ctrl.erase())
                                .max_lines(Some(1))
                                .decoration(Some(
                                    InputDecoration::new()
                                        .label_text("Filter log messages")
                                        .border(OutlineInputBorder::new()),
                                ))
                                .into_widget(),
                        ],
                        log_rows,
                    ]
                    .concat(),
                )
                .into_widget(),
        );

        page_scroll(console_card)
    }
}
