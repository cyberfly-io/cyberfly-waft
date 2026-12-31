use std::rc::Rc;

use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextEditingControllerLeaf, TextOverflow, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    Divider, FilledButton, FilterChip, IconButton, Icons, InputDecoration, OutlineInputBorder,
    OutlinedButton, TextField, Theme,
};
use waft_widgets::{
    BuildContext, Column, Container, CrossAxisAlignment, Expanded, Icon, Row, State, StateData,
    StatefulWidget, Text, TextEditingController, WidgetRef, Wrap, state_accessors,
};

use crate::screens::page_scroll;
use crate::state::{
    CyberflyAppState, delete_entry_action, distinct_databases, store_data_action,
    trigger_sync_action,
};
use crate::theme::{
    ACCENT_CYAN, ACCENT_INDIGO, copy_with_snack, empty_state, section_card_icon, status_badge,
};

#[derive(Debug, Clone)]
pub struct DataScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for DataScreen {
    type State = DataScreenState;

    fn create_state(&self) -> Self::State {
        DataScreenState {
            state: StateData::new(),
            db_ctrl: None,
            key_ctrl: None,
            val_ctrl: None,
            selected_db: None,
        }
    }
}

pub struct DataScreenState {
    state: StateData<DataScreen>,
    db_ctrl: Option<Ref<TextEditingController>>,
    key_ctrl: Option<Ref<TextEditingController>>,
    val_ctrl: Option<Ref<TextEditingController>>,
    selected_db: Option<String>,
}

impl State for DataScreenState {
    type Widget = DataScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let db = TextEditingController::new(app).text(app, "default");
        let k = TextEditingController::new(app);
        let v = TextEditingController::new(app);
        let st = app.get_mut(self);
        st.db_ctrl = Some(db);
        st.key_ctrl = Some(k);
        st.val_ctrl = Some(v);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        let ctrls = {
            let st = app.get_mut(self);
            [st.db_ctrl.take(), st.key_ctrl.take(), st.val_ctrl.take()]
        };
        for c in ctrls.into_iter().flatten() {
            c.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        let db_ctrl = app.get(self).db_ctrl.clone().expect("db");
        let key_ctrl = app.get(self).key_ctrl.clone().expect("key");
        let val_ctrl = app.get(self).val_ctrl.clone().expect("val");
        let selected_db = app.get(self).selected_db.clone();

        let dbs = distinct_databases(&snap.entries);
        let db_c = db_ctrl.clone();
        let key_c = key_ctrl.clone();
        let val_c = val_ctrl.clone();
        let e_store = entity.clone();
        let e_sync = entity.clone();

        let submit_section = section_card_icon(
            Icons::edit_note(),
            ACCENT_CYAN,
            "Submit Signed CRDT Entry",
            Some("Signed automatically with your wallet's Ed25519 key & gossiped across peers."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children([
                    TextField::new()
                        .controller(db_ctrl.erase())
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Database Name")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    TextField::new()
                        .controller(key_ctrl.erase())
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Key")
                                .hint_text("sensor_temp")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    TextField::new()
                        .controller(val_ctrl.erase())
                        .max_lines(Some(3))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Value (String or JSON)")
                                .hint_text("{\"c\": 24.5}")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    Wrap::new()
                        .spacing(10.0)
                        .run_spacing(10.0)
                        .children([
                            FilledButton::new(
                                Some(Listener::new(move |app| {
                                    let db = db_c.text_value(app).trim().to_owned();
                                    let k = key_c.text_value(app).trim().to_owned();
                                    let v = val_c.text_value(app).trim().to_owned();
                                    key_c.set_text(app, "");
                                    val_c.set_text(app, "");
                                    store_data_action(app, e_store.clone(), db, k, v);
                                })),
                                Some(Text::new("Sign & Store")),
                            )
                            .into_widget(),
                            OutlinedButton::new(
                                Some(Listener::new(move |app| {
                                    trigger_sync_action(app, e_sync.clone());
                                })),
                                Some(
                                    Row::new()
                                        .main_axis_size(waft::MainAxisSize::Min)
                                        .spacing(6.0)
                                        .children([
                                            Icon::new(Some(Icons::sync())).size(16.0).into_widget(),
                                            Text::new("Trigger Network Sync").into_widget(),
                                        ]),
                                ),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        );

        let scheme = &Theme::of(app, context).color_scheme;
        let row_bg = scheme.surface_container();
        let row_border = scheme.outline_variant();
        let _ = Divider::new();

        let mut filter_chips = vec![
            FilterChip::new(
                Text::new("All Databases"),
                Some(Rc::new(move |app: &mut App, _sel: bool| {
                    self.set_state(app, |st| st.selected_db = None);
                })),
            )
            .selected(selected_db.is_none())
            .into_widget(),
        ];
        for db in dbs {
            let db_copy = db.clone();
            let is_sel = selected_db.as_deref() == Some(db.as_str());
            filter_chips.push(
                FilterChip::new(
                    Text::new(&db),
                    Some(Rc::new(move |app: &mut App, _sel: bool| {
                        let d = db_copy.clone();
                        self.set_state(app, |st| st.selected_db = Some(d));
                    })),
                )
                .selected(is_sel)
                .into_widget(),
            );
        }

        let visible: Vec<_> = snap
            .entries
            .iter()
            .filter(|e| {
                selected_db
                    .as_ref()
                    .map(|sel| &e.db_name == sel)
                    .unwrap_or(true)
            })
            .cloned()
            .collect();

        let rows: Vec<WidgetRef> = if visible.is_empty() {
            vec![empty_state(
                Icons::storage(),
                "No CRDT Entries Stored",
                "Submit a signed key-value pair above or run Network Sync to fetch records from peers.",
            )]
        } else {
            visible
                .into_iter()
                .map(|entry| {
                    let db_del = entry.db_name.clone();
                    let key_del = entry.key.clone();
                    let val_copy = entry.value.clone();
                    let e_del = entity.clone();

                    Container::new()
                        .padding(EdgeInsets::all(12.0))
                        .decoration(
                            BoxDecoration::new()
                                .color(row_bg)
                                .border_radius(BorderRadius::circular(12.0))
                                .border(Border::all(
                                    row_border,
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
                                    Row::new()
                                        .spacing(6.0)
                                        .cross_axis_alignment(CrossAxisAlignment::Center)
                                        .children([
                                            Expanded::new(
                                                Row::new()
                                                    .spacing(8.0)
                                                    .cross_axis_alignment(CrossAxisAlignment::Center)
                                                    .children([
                                                        status_badge(&entry.db_name, ACCENT_CYAN),
                                                        Expanded::new(
                                                            Text::new(&entry.key)
                                                                .max_lines(1)
                                                                .overflow(TextOverflow::Ellipsis)
                                                                .style(
                                                                    TextStyle::new()
                                                                        .font_weight(FontWeight::W600),
                                                                ),
                                                        )
                                                        .into_widget(),
                                                    ]),
                                            )
                                            .into_widget(),
                                            Row::new()
                                                .spacing(2.0)
                                                .main_axis_size(waft::MainAxisSize::Min)
                                                .children([
                                                    IconButton::new(
                                                        Some(Listener::new(move |app| {
                                                            copy_with_snack(
                                                                app,
                                                                context,
                                                                &val_copy,
                                                                "value",
                                                            );
                                                        })),
                                                        Icon::new(Some(Icons::content_copy()))
                                                            .size(18.0),
                                                    )
                                                    .tooltip("Copy value")
                                                    .into_widget(),
                                                    IconButton::new(
                                                        Some(Listener::new(move |app| {
                                                            delete_entry_action(
                                                                app,
                                                                &e_del,
                                                                &db_del,
                                                                &key_del,
                                                            );
                                                        })),
                                                        Icon::new(Some(Icons::delete())).size(18.0),
                                                    )
                                                    .tooltip("Delete entry")
                                                    .into_widget(),
                                                ])
                                                .into_widget(),
                                        ])
                                        .into_widget(),
                                    Text::new(&entry.value)
                                        .max_lines(4)
                                        .style(
                                            TextStyle::new()
                                                .font_family("monospace")
                                                .font_size(12.0),
                                        )
                                        .into_widget(),
                                ]),
                        )
                        .into_widget()
                })
                .collect()
        };

        let explorer_section = section_card_icon(
            Icons::storage(),
            ACCENT_INDIGO,
            &format!("Data Explorer ({} entries)", snap.entries.len()),
            selected_db.as_deref(),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children(
                    [
                        vec![
                            Wrap::new()
                                .spacing(6.0)
                                .run_spacing(6.0)
                                .children(filter_chips)
                                .into_widget(),
                        ],
                        rows,
                    ]
                    .concat(),
                )
                .into_widget(),
        );

        page_scroll(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(14.0)
                .children([submit_section, explorer_section])
                .into_widget(),
        )
    }
}
