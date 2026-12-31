use std::rc::Rc;

use cyberfly_core::models::{BackendMode, ThemePreference};
use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextEditingControllerLeaf, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    AlertDialog, ButtonSegment, Divider, FilledButton, Icons, InputDecoration,
    LinearProgressIndicator, ListTile, OutlineInputBorder, OutlinedButton, SegmentedButton,
    ShowDialog, Switch, TextButton, TextField, Theme,
};
use waft_widgets::{
    BuildContext, Column, Container, CrossAxisAlignment, Icon, Navigator, Row, State, StateData,
    StatefulWidget, Text, TextEditingController, WidgetRef, Wrap, state_accessors,
};

use crate::platform::embedded_p2p_supported;
use crate::screens::{page_scroll, show_pin_confirm_dialog};
use crate::state::{
    CyberflyAppState, refresh_remote_action, reset_wallet_and_node, set_theme_preference,
};
use crate::theme::{
    ACCENT_CYAN, ACCENT_INDIGO, STATUS_AMBER, STATUS_GREEN, STATUS_RED, adaptive_accent,
    copy_with_snack, section_card_icon, show_snack, status_badge,
};

#[derive(Debug, Clone)]
pub struct SettingsScreen {
    pub inference_only: bool,
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for SettingsScreen {
    type State = SettingsScreenState;

    fn create_state(&self) -> Self::State {
        SettingsScreenState {
            state: StateData::new(),
            prompt_ctrl: None,
            remote_url_ctrl: None,
            peers_ctrl: None,
            region_ctrl: None,
        }
    }
}

pub struct SettingsScreenState {
    state: StateData<SettingsScreen>,
    prompt_ctrl: Option<Ref<TextEditingController>>,
    remote_url_ctrl: Option<Ref<TextEditingController>>,
    peers_ctrl: Option<Ref<TextEditingController>>,
    region_ctrl: Option<Ref<TextEditingController>>,
}

impl State for SettingsScreenState {
    type Widget = SettingsScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let s = app.read(&self.widget(app).state).settings.clone();
        let url_c = TextEditingController::new(app).text(app, &s.remote_node_url);
        let peers_c = TextEditingController::new(app).text(app, s.bootstrap_peers.join("\n"));
        let reg_c = TextEditingController::new(app).text(app, s.region.as_deref().unwrap_or(""));
        let prompt = TextEditingController::new(app);
        let st = app.get_mut(self);
        st.prompt_ctrl = Some(prompt);
        st.remote_url_ctrl = Some(url_c);
        st.peers_ctrl = Some(peers_c);
        st.region_ctrl = Some(reg_c);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        let ctrls = {
            let st = app.get_mut(self);
            [
                st.prompt_ctrl.take(),
                st.remote_url_ctrl.take(),
                st.peers_ctrl.take(),
                st.region_ctrl.take(),
            ]
        };
        for c in ctrls.into_iter().flatten() {
            c.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        if self.widget(app).inference_only {
            let prompt = app.get(self).prompt_ctrl.clone().expect("prompt");
            let scheme = Theme::of(app, context).color_scheme.clone();
            let muted = scheme.on_surface_variant();

            let mut model_rows: Vec<WidgetRef> = Vec::new();
            for (position, (embed, title, subtitle)) in [
                (false, "Chat model", "Generates text responses on this device."),
                (
                    true,
                    "Embedding model",
                    "Turns text into vector embeddings on this device.",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let index = usize::from(embed);
                let ready = snap.model_ready[index];
                let preparing = snap.model_preparing[index];
                let accent = adaptive_accent(
                    if ready {
                        STATUS_GREEN
                    } else if preparing {
                        ACCENT_CYAN
                    } else {
                        STATUS_AMBER
                    },
                    &scheme,
                );
                let status_line = snap.model_status[index].trim().to_owned();
                let trailing: WidgetRef = if ready {
                    status_badge("Ready", STATUS_GREEN)
                } else if preparing {
                    status_badge("Preparing", ACCENT_CYAN)
                } else {
                    let e = entity.clone();
                    TextButton::new(
                        Some(Listener::new(move |app: &mut App| {
                            crate::state::download_model(app, e.clone(), embed);
                        })),
                        Some(Text::new("Retry")),
                    )
                    .into_widget()
                };
                model_rows.push(
                    ListTile::new()
                        .leading(
                            Icon::new(Some(if embed { Icons::memory() } else { Icons::bolt() }))
                                .color(accent),
                        )
                        .title(Text::new(title))
                        .subtitle(Text::new(if status_line.is_empty() {
                            subtitle.to_owned()
                        } else {
                            status_line
                        }))
                        .trailing(trailing)
                        .into_widget(),
                );
                if position == 0 {
                    model_rows.push(Divider::new().into_widget());
                }
            }

            let generate_button = {
                let e = entity.clone();
                let ctrl = prompt.clone();
                let listener = if snap.inference_busy || !snap.model_ready[0] {
                    None
                } else {
                    Some(Listener::new(move |app: &mut App| {
                        let text = ctrl.text_value(app).trim().to_owned();
                        if text.is_empty() {
                            show_snack(app, context, "Enter a prompt first");
                            return;
                        }
                        crate::state::run_local_inference(app, e.clone(), text, false);
                    }))
                };
                FilledButton::new(listener, Some(Text::new("Generate text"))).into_widget()
            };

            let embed_button = {
                let e = entity.clone();
                let ctrl = prompt.clone();
                let listener = if snap.inference_busy || !snap.model_ready[1] {
                    None
                } else {
                    Some(Listener::new(move |app: &mut App| {
                        let text = ctrl.text_value(app).trim().to_owned();
                        if text.is_empty() {
                            show_snack(app, context, "Enter text to embed first");
                            return;
                        }
                        crate::state::run_local_inference(app, e.clone(), text, true);
                    }))
                };
                OutlinedButton::new(listener, Some(Text::new("Embed text"))).into_widget()
            };

            let any_preparing = snap.model_preparing[0] || snap.model_preparing[1];
            let mut controls: Vec<WidgetRef> = vec![
                Text::new(
                    "Run chat and embedding requests privately on this device. Nothing leaves the device while a request runs.",
                )
                .style(TextStyle::new().font_size(12.5).color(muted))
                .into_widget(),
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .children(model_rows)
                    .into_widget(),
            ];
            if any_preparing {
                controls.push(LinearProgressIndicator::new().into_widget());
            }
            controls.push(
                TextField::new()
                    .controller(prompt.erase())
                    .max_lines(Some(4))
                    .decoration(Some(
                        InputDecoration::new()
                            .label_text("Prompt or text")
                            .hint_text("Ask a question or paste text to embed")
                            .border(OutlineInputBorder::new()),
                    ))
                    .into_widget(),
            );
            controls.push(
                Wrap::new()
                    .spacing(10.0)
                    .run_spacing(10.0)
                    .children([generate_button, embed_button])
                    .into_widget(),
            );
            if snap.inference_busy {
                controls.push(LinearProgressIndicator::new().into_widget());
            }
            if !snap.inference_result.trim().is_empty() {
                controls.push(
                    Container::new()
                        .padding(EdgeInsets::all(14.0))
                        .decoration(
                            BoxDecoration::new()
                                .color(scheme.surface_container_high())
                                .border_radius(BorderRadius::circular(12.0))
                                .border(Border::all(
                                    scheme.outline_variant(),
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
                                    Text::new("Output")
                                        .style(
                                            TextStyle::new()
                                                .font_size(11.0)
                                                .font_weight(FontWeight::W600)
                                                .color(muted),
                                        )
                                        .into_widget(),
                                    Text::new(snap.inference_result.clone())
                                        .style(
                                            TextStyle::new()
                                                .font_size(13.0)
                                                .font_family("monospace"),
                                        )
                                        .into_widget(),
                                ]),
                        )
                        .into_widget(),
                );
            }
            return page_scroll(section_card_icon(
                Icons::memory(),
                ACCENT_CYAN,
                "Local Inference",
                Some("Private on-device execution"),
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(12.0)
                    .children(controls)
                    .into_widget(),
            ));
        }
        let url_ctrl = app.get(self).remote_url_ctrl.clone().expect("url");
        let peers_ctrl = app.get(self).peers_ctrl.clone().expect("peers");
        let region_ctrl = app.get(self).region_ctrl.clone().expect("region");

        let scheme = Theme::of(app, context).color_scheme.clone();
        let error_color = adaptive_accent(STATUS_RED, &scheme);
        let cyan = adaptive_accent(ACCENT_CYAN, &scheme);
        let is_embedded = snap.settings.backend_mode == BackendMode::Embedded;
        let can_embed = embedded_p2p_supported();

        let mut backend_segments = vec![
            ButtonSegment::new(0usize)
                .icon(Icon::new(Some(Icons::hub())))
                .label(Text::new("Embedded P2P"))
                .enabled(can_embed),
            ButtonSegment::new(1usize)
                .icon(Icon::new(Some(Icons::cloud_queue())))
                .label(Text::new("Remote GraphQL")),
        ];
        let _ = &mut backend_segments;

        let backend_section = section_card_icon(
            Icons::dns(),
            ACCENT_CYAN,
            "Backend Mode & Network Endpoints",
            Some("Switch between Embedded Iroh 1.6 P2P Node and Remote GraphQL endpoint."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    SegmentedButton::new(
                        backend_segments,
                        vec![if is_embedded { 0 } else { 1 }],
                    )
                    .on_selection_changed({
                        let e = entity.clone();
                        move |app: &mut App, sel: Vec<usize>| {
                            if let Some(idx) = sel.first().copied() {
                                app.update(&e, |s, cx| {
                                    s.settings.backend_mode = if idx == 0 {
                                        BackendMode::Embedded
                                    } else {
                                        BackendMode::Remote
                                    };
                                    s.persist_settings();
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .into_widget(),
                    TextField::new()
                        .controller(url_ctrl.erase())
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Remote Node Base URL")
                                .hint_text("http://localhost:31003")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    TextField::new()
                        .controller(region_ctrl.erase())
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Node Region (optional)")
                                .hint_text("us-east / eu-central")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    TextField::new()
                        .controller(peers_ctrl.erase())
                        .max_lines(Some(3))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Bootstrap & Manual Peers (one per line)")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    Wrap::new()
                        .spacing(8.0)
                        .run_spacing(8.0)
                        .children([
                            FilledButton::new(
                                Some(Listener::new({
                                    let e = entity.clone();
                                    let u_c = url_ctrl.clone();
                                    let p_c = peers_ctrl.clone();
                                    let r_c = region_ctrl.clone();
                                    move |app| {
                                        let url = u_c.text_value(app).trim().to_owned();
                                        let reg = r_c.text_value(app).trim().to_owned();
                                        let peers: Vec<String> = p_c
                                            .text_value(app)
                                            .lines()
                                            .map(|l| l.trim().to_owned())
                                            .filter(|l| !l.is_empty())
                                            .collect();
                                        app.update(&e, |s, cx| {
                                            if !url.is_empty() {
                                                s.settings.remote_node_url = url;
                                            }
                                            s.settings.region = if reg.is_empty() {
                                                None
                                            } else {
                                                Some(reg)
                                            };
                                            s.settings.bootstrap_peers = peers;
                                            s.persist_settings();
                                            cx.notify();
                                        });
                                        show_snack(app, context, "Settings saved");
                                    }
                                })),
                                Some(Text::new("Save Configuration")),
                            )
                            .into_widget(),
                            OutlinedButton::new(
                                Some(Listener::new({
                                    let e = entity.clone();
                                    move |app| refresh_remote_action(app, e.clone())
                                })),
                                Some(Text::new("Test Remote GraphQL")),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        );

        let theme_idx = match snap.settings.theme {
            ThemePreference::Dark => 0usize,
            ThemePreference::Light => 1usize,
            ThemePreference::System => 2usize,
        };
        let appearance_section = section_card_icon(
            Icons::palette(),
            ACCENT_INDIGO,
            "Appearance & Runtime Behavior",
            Some("Material 3 dark, light, or system-synchronized appearance"),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    ListTile::new()
                        .leading(Icon::new(Some(Icons::bolt())).color(cyan))
                        .title(Text::new("Auto-start P2P node on launch"))
                        .subtitle(Text::new("Connect to Iroh relay and bootstrap mesh automatically"))
                        .trailing(
                            Switch::new(
                                snap.settings.auto_start,
                                Some(Rc::new({
                                    let e = entity.clone();
                                    move |app, val| {
                                        app.update(&e, |s, cx| {
                                            s.settings.auto_start = val;
                                            s.persist_settings();
                                            cx.notify();
                                        });
                                    }
                                })),
                            ),
                        )
                        .into_widget(),
                    Divider::new().into_widget(),
                    SegmentedButton::new(
                        vec![
                            ButtonSegment::new(0usize)
                                .icon(Icon::new(Some(Icons::dark_mode())))
                                .label(Text::new("Dark")),
                            ButtonSegment::new(1usize)
                                .icon(Icon::new(Some(Icons::light_mode())))
                                .label(Text::new("Light")),
                            ButtonSegment::new(2usize)
                                .icon(Icon::new(Some(Icons::brightness_auto())))
                                .label(Text::new("System")),
                        ],
                        vec![theme_idx],
                    )
                    .on_selection_changed({
                        let e = entity.clone();
                        move |app: &mut App, sel: Vec<usize>| {
                            if let Some(idx) = sel.first().copied() {
                                let target = match idx {
                                    0 => ThemePreference::Dark,
                                    1 => ThemePreference::Light,
                                    _ => ThemePreference::System,
                                };
                                set_theme_preference(app, &e, target);
                            }
                        }
                    })
                    .into_widget(),
                ])
                .into_widget(),
        );

        let security_section = section_card_icon(
            Icons::security(),
            STATUS_RED,
            "Security & Recovery",
            Some("Protected behind your 6-digit security PIN."),
            Wrap::new()
                .spacing(10.0)
                .run_spacing(10.0)
                .children([
                    OutlinedButton::new(
                        Some(Listener::new({
                            let e = entity.clone();
                            move |app| {
                                app.update(&e, |s, cx| {
                                    s.is_locked = true;
                                    cx.notify();
                                });
                            }
                        })),
                        Some(
                            Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                                    Icon::new(Some(Icons::lock())).size(16.0).into_widget(),
                                    Text::new("Lock App Now").into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
                    FilledButton::tonal(
                        Some(Listener::new({
                            let e = entity.clone();
                            let phrase_opt = snap.wallet.as_ref().map(|w| w.mnemonic.clone());
                            move |app| {
                                let Some(phrase) = phrase_opt.clone() else { return };
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Reveal Recovery Phrase",
                                    "Enter your PIN to reveal your 12-word recovery phrase.",
                                    move |app, ctx| {
                                        let p_copy = phrase.clone();
                                        ShowDialog::new(Rc::new(move |_app, d_ctx| {
                                            let p_btn = p_copy.clone();
                                            AlertDialog::new()
                                                .title(Text::new("12-Word Seed Phrase"))
                                                .content(
                                                    Text::new(&p_copy).style(
                                                        TextStyle::new().font_family("monospace"),
                                                    ),
                                                )
                                                .actions([
                                                    TextButton::new(
                                                        Some(Listener::new(move |app| {
                                                            copy_with_snack(
                                                                app,
                                                                d_ctx,
                                                                &p_btn,
                                                                "seed phrase",
                                                            );
                                                        })),
                                                        Some(Text::new("Copy")),
                                                    )
                                                    .into_widget(),
                                                    FilledButton::new(
                                                        Some(Listener::new(move |app| {
                                                            Navigator::pop(app, d_ctx, None);
                                                        })),
                                                        Some(Text::new("Done")),
                                                    )
                                                    .into_widget(),
                                                ])
                                                .into_widget()
                                        }))
                                        .show(app, ctx);
                                    },
                                );
                            }
                        })),
                        Some(Text::new("Export Seed Phrase")),
                    )
                    .into_widget(),
                    OutlinedButton::new(
                        Some(Listener::new({
                            let e = entity.clone();
                            move |app| {
                                let e_reset = e.clone();
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Reset Wallet & Node",
                                    "This deletes your local wallet, PIN, and node settings!",
                                    move |app, _ctx| {
                                        reset_wallet_and_node(app, e_reset.clone());
                                    },
                                );
                            }
                        })),
                        Some(
                            Text::new("Reset Wallet & Node")
                                .style(
                                    TextStyle::new()
                                        .color(error_color)
                                        .font_weight(FontWeight::W600),
                                ),
                        ),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        );

        let ai_profile_hint = if cfg!(any(target_os = "android", target_os = "ios")) {
            "Opt in to LiteRT-LM mobile execution (gemma-4-E2B-it-litert-lm)"
        } else {
            "Opt in to desktop AI execution (gemma-4-e4b-it-qat + embeddinggemma-2)"
        };
        let edge_ai_section = section_card_icon(
            Icons::memory(),
            ACCENT_CYAN,
            "AI Worker (Opt-In)",
            Some("Preferences for network resource sharing. Local inference below runs on request."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    ListTile::new()
                        .title(Text::new("Enable Local AI Worker (Experimental)"))
                        .subtitle(Text::new(ai_profile_hint))
                        .trailing(
                            Switch::new(
                                snap.settings.edge_ai_opt_in,
                                Some(Rc::new({
                                    let e = entity.clone();
                                    move |app, val| {
                                        app.update(&e, |s, cx| {
                                            s.settings.edge_ai_opt_in = val;
                                            s.persist_settings();
                                            cx.notify();
                                        });
                                    }
                                })),
                            ),
                        )
                        .into_widget(),
                    Divider::new().into_widget(),
                    ListTile::new()
                        .title(Text::new("Require Charger"))
                        .subtitle(Text::new("Pause edge AI tasks whenever running on battery"))
                        .trailing(
                            Switch::new(
                                snap.settings.edge_ai_require_charging,
                                Some(Rc::new({
                                    let e = entity.clone();
                                    move |app, val| {
                                        app.update(&e, |s, cx| {
                                            s.settings.edge_ai_require_charging = val;
                                            s.persist_settings();
                                            cx.notify();
                                        });
                                    }
                                })),
                            ),
                        )
                        .into_widget(),
                    Divider::new().into_widget(),
                    ListTile::new()
                        .title(Text::new("Wi-Fi Only Model Downloads"))
                        .subtitle(Text::new("Prevent model weight downloads over metered cellular links"))
                        .trailing(
                            Switch::new(
                                snap.settings.edge_ai_wifi_only,
                                Some(Rc::new({
                                    let e = entity.clone();
                                    move |app, val| {
                                        app.update(&e, |s, cx| {
                                            s.settings.edge_ai_wifi_only = val;
                                            s.persist_settings();
                                            cx.notify();
                                        });
                                    }
                                })),
                            ),
                        )
                        .into_widget(),
                ])
                .into_widget(),
        );

        let muted_note = Text::new(format!(
            "Manual pinned Iroh peers: {}",
            if snap.settings.manual_peers.is_empty() {
                "none".to_owned()
            } else {
                snap.settings.manual_peers.join(", ")
            }
        ))
        .style(
            TextStyle::new()
                .font_size(12.0)
                .color(Theme::of(app, context).color_scheme.on_surface_variant()),
        )
        .into_widget();

        let mut sections = vec![backend_section, appearance_section, edge_ai_section];
        sections.extend([security_section, muted_note]);
        page_scroll(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(14.0)
                .children(sections)
                .into_widget(),
        )
    }
}
