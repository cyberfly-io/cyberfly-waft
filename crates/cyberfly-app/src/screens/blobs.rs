use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextEditingControllerLeaf, TextOverflow, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    Card, FilledButton, IconButton, Icons, InputDecoration, OutlineInputBorder, OutlinedButton,
    TextField, Theme,
};
use waft_widgets::{
    BuildContext, Column, Container, CrossAxisAlignment, Expanded, Icon, Padding, Row, State,
    StateData, StatefulWidget, Text, TextEditingController, WidgetRef, state_accessors,
};

use crate::screens::{page_scroll, show_qr_dialog};
use crate::state::{
    CyberflyAppState, add_blob_action, dial_peer_action, download_blob_action, read_blob_action,
    refresh_blobs_action,
};
use crate::theme::{
    ACCENT_CYAN, ACCENT_INDIGO, CopyableRow, STATUS_GREEN, adaptive_accent, copy_with_snack,
    empty_state, format_bytes, section_card_icon, short_id,
};

#[derive(Debug, Clone)]
pub struct BlobsScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for BlobsScreen {
    type State = BlobsScreenState;

    fn create_state(&self) -> Self::State {
        BlobsScreenState {
            state: StateData::new(),
            dial_ctrl: None,
            blob_label_ctrl: None,
            blob_content_ctrl: None,
            ticket_ctrl: None,
        }
    }
}

pub struct BlobsScreenState {
    state: StateData<BlobsScreen>,
    dial_ctrl: Option<Ref<TextEditingController>>,
    blob_label_ctrl: Option<Ref<TextEditingController>>,
    blob_content_ctrl: Option<Ref<TextEditingController>>,
    ticket_ctrl: Option<Ref<TextEditingController>>,
}

impl State for BlobsScreenState {
    type Widget = BlobsScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let d = TextEditingController::new(app);
        let l = TextEditingController::new(app);
        let c = TextEditingController::new(app);
        let t = TextEditingController::new(app);
        let st = app.get_mut(self);
        st.dial_ctrl = Some(d);
        st.blob_label_ctrl = Some(l);
        st.blob_content_ctrl = Some(c);
        st.ticket_ctrl = Some(t);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        let ctrls = {
            let st = app.get_mut(self);
            [
                st.dial_ctrl.take(),
                st.blob_label_ctrl.take(),
                st.blob_content_ctrl.take(),
                st.ticket_ctrl.take(),
            ]
        };
        for c in ctrls.into_iter().flatten() {
            c.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        let st = app.get(self);
        let dial_ctrl = st.dial_ctrl.clone().expect("dial");
        let label_ctrl = st.blob_label_ctrl.clone().expect("label");
        let content_ctrl = st.blob_content_ctrl.clone().expect("content");
        let ticket_ctrl = st.ticket_ctrl.clone().expect("ticket");

        let dial_c = dial_ctrl.clone();
        let e_dial = entity.clone();
        let dial_section = section_card_icon(
            Icons::link(),
            ACCENT_CYAN,
            "Direct Peer Dial & MemoryLookup (Iroh 1.6)",
            Some("Paste an EndpointTicket, BlobTicket, node_id@ip:port, or raw EndpointId."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children([
                    CopyableRow {
                        label: "This Node's EndpointTicket".to_owned(),
                        value: snap.node_info.endpoint_ticket.clone().unwrap_or_default(),
                        copy_label: "EndpointTicket".to_owned(),
                    }
                    .into_widget(),
                    TextField::new()
                        .controller(dial_ctrl.erase())
                        .max_lines(Some(2))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Peer Target (EndpointTicket / BlobTicket / ID)")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    FilledButton::new(
                        Some(Listener::new(move |app| {
                            let target = dial_c.text_value(app).trim().to_owned();
                            dial_c.set_text(app, "");
                            dial_peer_action(app, e_dial.clone(), target);
                        })),
                        Some(
                            Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                                    Icon::new(Some(Icons::link())).size(16.0).into_widget(),
                                    Text::new("Dial & Pin Peer").into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        );

        let lbl_c = label_ctrl.clone();
        let cnt_c = content_ctrl.clone();
        let e_add = entity.clone();

        let tkt_c = ticket_ctrl.clone();
        let e_dl = entity.clone();

        let publish_section = section_card_icon(
            Icons::cloud_upload(),
            ACCENT_INDIGO,
            "Iroh-Blobs Content-Addressed Storage (BLAKE3)",
            Some("Add payloads to generate shareable BlobTickets, or fetch from any peer ticket."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    TextField::new()
                        .controller(label_ctrl.erase())
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Optional Label")
                                .hint_text("config.json / model-manifest")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    TextField::new()
                        .controller(content_ctrl.erase())
                        .max_lines(Some(4))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Blob Payload (Text / JSON)")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    FilledButton::new(
                        Some(Listener::new(move |app| {
                            let lbl_raw = lbl_c.text_value(app).trim().to_owned();
                            let lbl = if lbl_raw.is_empty() {
                                None
                            } else {
                                Some(lbl_raw)
                            };
                            let data = cnt_c.text_value(app).to_owned();
                            lbl_c.set_text(app, "");
                            cnt_c.set_text(app, "");
                            add_blob_action(app, e_add.clone(), data, lbl);
                        })),
                        Some(Text::new("Store Blob & Mint Ticket")),
                    )
                    .into_widget(),
                    TextField::new()
                        .controller(ticket_ctrl.erase())
                        .max_lines(Some(2))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Download from Peer BlobTicket")
                                .hint_text("blobaa...")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    FilledButton::tonal(
                        Some(Listener::new(move |app| {
                            let t = tkt_c.text_value(app).trim().to_owned();
                            tkt_c.set_text(app, "");
                            download_blob_action(app, e_dl.clone(), t, None);
                        })),
                        Some(
                            Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                                    Icon::new(Some(Icons::cloud_download()))
                                        .size(16.0)
                                        .into_widget(),
                                    Text::new("Download Verified Blob").into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        );

        let scheme = Theme::of(app, context).color_scheme.clone();
        let row_bg = scheme.surface_container();
        let row_border = scheme.outline_variant();
        let green = adaptive_accent(STATUS_GREEN, &scheme);
        let cyan = adaptive_accent(ACCENT_CYAN, &scheme);

        let blob_rows: Vec<WidgetRef> = if snap.blobs.is_empty() {
            vec![empty_state(
                Icons::cloud_download(),
                "Local BLAKE3 Blob Store Empty",
                "Store a payload above to mint an Iroh BlobTicket or fetch one from a peer.",
            )]
        } else {
            snap.blobs
                .iter()
                .map(|blob| {
                    let t_copy = blob.ticket.clone();
                    let t_qr = blob.ticket.clone();
                    let h_read = blob.hash.clone();
                    let e_read = entity.clone();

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
                                                Column::new()
                                                    .cross_axis_alignment(CrossAxisAlignment::Start)
                                                    .spacing(2.0)
                                                    .children([
                                                        Text::new(
                                                            blob.label
                                                                .as_deref()
                                                                .unwrap_or("Untitled Blob"),
                                                        )
                                                        .max_lines(1)
                                                        .overflow(TextOverflow::Ellipsis)
                                                        .style(
                                                            TextStyle::new()
                                                                .font_weight(FontWeight::W600),
                                                        )
                                                        .into_widget(),
                                                        Text::new(format!(
                                                            "BLAKE3: {} • {}",
                                                            short_id(&blob.hash),
                                                            format_bytes(blob.size_bytes)
                                                        ))
                                                        .max_lines(1)
                                                        .overflow(TextOverflow::Ellipsis)
                                                        .style(
                                                            TextStyle::new()
                                                                .font_size(12.0)
                                                                .color(green),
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
                                                            read_blob_action(
                                                                app,
                                                                e_read.clone(),
                                                                h_read.clone(),
                                                            );
                                                        })),
                                                        Icon::new(Some(Icons::visibility()))
                                                            .size(18.0),
                                                    )
                                                    .tooltip("Inspect payload")
                                                    .into_widget(),
                                                    IconButton::new(
                                                        Some(Listener::new(move |app| {
                                                            copy_with_snack(
                                                                app,
                                                                context,
                                                                &t_copy,
                                                                "BlobTicket",
                                                            );
                                                        })),
                                                        Icon::new(Some(Icons::content_copy()))
                                                            .size(18.0),
                                                    )
                                                    .tooltip("Copy BlobTicket")
                                                    .into_widget(),
                                                    IconButton::new(
                                                        Some(Listener::new(move |app| {
                                                            show_qr_dialog(
                                                                app,
                                                                context,
                                                                "Iroh BlobTicket",
                                                                "Scan or paste in Blobs & P2P to download with BLAKE3 verification.",
                                                                t_qr.clone(),
                                                            );
                                                        })),
                                                        Icon::new(Some(Icons::qr_code()))
                                                            .size(18.0),
                                                    )
                                                    .tooltip("Show BlobTicket QR")
                                                    .into_widget(),
                                                ])
                                                .into_widget(),
                                        ])
                                        .into_widget(),
                                    Text::new(&blob.ticket)
                                        .max_lines(2)
                                        .overflow(TextOverflow::Ellipsis)
                                        .style(
                                            TextStyle::new()
                                                .font_size(11.0)
                                                .font_family("monospace")
                                                .color(cyan),
                                        )
                                        .into_widget(),
                                ]),
                        )
                        .into_widget()
                })
                .collect()
        };

        let mut list_children = vec![
            OutlinedButton::new(
                Some(Listener::new({
                    let e = entity.clone();
                    move |app| refresh_blobs_action(app, e.clone())
                })),
                Some(Text::new("Refresh Blob Store")),
            )
            .into_widget(),
        ];
        if let Some((hash, content)) = &snap.blob_preview {
            list_children.push(
                Card::filled()
                    .child(
                        Padding::new(EdgeInsets::all(12.0)).child(
                            Column::new()
                                .cross_axis_alignment(CrossAxisAlignment::Start)
                                .spacing(6.0)
                                .children([
                                    Text::new(format!("Preview ({})", short_id(hash)))
                                        .style(TextStyle::new().font_weight(FontWeight::W600))
                                        .into_widget(),
                                    Text::new(content)
                                        .max_lines(12)
                                        .style(
                                            TextStyle::new()
                                                .font_family("monospace")
                                                .font_size(12.0),
                                        )
                                        .into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
            );
        }
        list_children.extend(blob_rows);

        let blobs_list = section_card_icon(
            Icons::folder_zip(),
            STATUS_GREEN,
            &format!("Local Blob Store ({})", snap.blobs.len()),
            Some("Content-verified via bao-tree / iroh-blobs"),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children(list_children)
                .into_widget(),
        );

        page_scroll(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(14.0)
                .children([dial_section, publish_section, blobs_list])
                .into_widget(),
        )
    }
}
