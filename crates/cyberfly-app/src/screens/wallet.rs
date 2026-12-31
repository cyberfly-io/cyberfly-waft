use cyberfly_core::kadena::{build_transfer_cfly_tx, build_transfer_kda_tx};
use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextEditingControllerLeaf, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    ButtonSegment, Divider, FilledButton, Icons, InputDecoration, OutlineInputBorder,
    OutlinedButton, SegmentedButton, TextField, Theme,
};
use waft_widgets::{
    AnyBoxConstraints, BuildContext, Column, Container, CrossAxisAlignment, Expanded, Icon,
    LayoutBuilder, Row, State, StateData, StatefulWidget, Text, TextEditingController, WidgetRef,
    Wrap, state_accessors,
};

use crate::screens::{page_scroll, show_pin_confirm_dialog, show_qr_dialog};
use crate::state::{CyberflyAppState, refresh_kadena_action, submit_kadena_tx};
use crate::theme::{
    ACCENT_CYAN, ACCENT_INDIGO, CopyableRow, STATUS_AMBER, STATUS_GREEN, adaptive_accent,
    hero_card, metric_grid, section_card_icon, short_id, status_badge,
};

#[derive(Debug, Clone)]
pub struct WalletScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for WalletScreen {
    type State = WalletScreenState;

    fn create_state(&self) -> Self::State {
        WalletScreenState {
            state: StateData::new(),
            to_ctrl: None,
            amount_ctrl: None,
            send_cfly: true,
        }
    }
}

pub struct WalletScreenState {
    state: StateData<WalletScreen>,
    to_ctrl: Option<Ref<TextEditingController>>,
    amount_ctrl: Option<Ref<TextEditingController>>,
    send_cfly: bool,
}

impl State for WalletScreenState {
    type Widget = WalletScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let ctrls = (
            TextEditingController::new(app),
            TextEditingController::new(app),
        );
        let st = app.get_mut(self);
        st.to_ctrl = Some(ctrls.0);
        st.amount_ctrl = Some(ctrls.1);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        let ctrls = {
            let st = app.get_mut(self);
            [st.to_ctrl.take(), st.amount_ctrl.take()]
        };
        for c in ctrls.into_iter().flatten() {
            c.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        let to_ctrl = app.get(self).to_ctrl.clone().expect("to ctrl");
        let amt_ctrl = app.get(self).amount_ctrl.clone().expect("amount ctrl");
        let send_cfly = app.get(self).send_cfly;

        let scheme = Theme::of(app, context).color_scheme.clone();
        let dark = scheme.brightness() == waft::Brightness::Dark;
        let muted = scheme.on_surface_variant();
        let cyan = adaptive_accent(ACCENT_CYAN, &scheme);
        let account = snap
            .wallet
            .as_ref()
            .map(|w| w.account.clone())
            .unwrap_or_else(|| "No wallet".to_owned());
        let pubkey = snap
            .wallet
            .as_ref()
            .map(|w| w.public_key.clone())
            .unwrap_or_default();

        let acct_qr = account.clone();
        let e_ref = entity.clone();

        let balances_section = hero_card(
            Icons::account_balance_wallet(),
            "Kadena Chain 1 Balances",
            Some("Live Chainweb Pact queries on mainnet01 / chain 1"),
            Some(status_badge("Chain 1", ACCENT_CYAN)),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    metric_grid(vec![
                        (
                            "CFLY Balance",
                            snap.cfly_balance
                                .map(|v| format!("{v:.4} CFLY"))
                                .unwrap_or_else(|| "Loading...".to_owned()),
                            ACCENT_CYAN,
                        ),
                        (
                            "KDA Balance",
                            snap.kda_balance
                                .map(|v| format!("{v:.4} KDA"))
                                .unwrap_or_else(|| "Loading...".to_owned()),
                            ACCENT_INDIGO,
                        ),
                        (
                            "Staking APY",
                            snap.apy
                                .map(|v| format!("{v:.2}%"))
                                .unwrap_or_else(|| "—".to_owned()),
                            STATUS_GREEN,
                        ),
                        (
                            "Linked Nodes",
                            snap.account_nodes.len().to_string(),
                            STATUS_AMBER,
                        ),
                    ]),
                    Wrap::new()
                        .spacing(10.0)
                        .run_spacing(10.0)
                        .children([
                            FilledButton::tonal(
                                Some(Listener::new(move |app| {
                                    show_qr_dialog(
                                        app,
                                        context,
                                        "Receive Kadena (Chain 1)",
                                        "Send CFLY or KDA on Chain 1 to this k: account.",
                                        acct_qr.clone(),
                                    );
                                })),
                                Some(
                                    Row::new()
                                        .main_axis_size(waft::MainAxisSize::Min)
                                        .spacing(6.0)
                                        .children([
                                            Icon::new(Some(Icons::qr_code()))
                                                .size(16.0)
                                                .into_widget(),
                                            Text::new("Receive QR").into_widget(),
                                        ]),
                                ),
                            )
                            .into_widget(),
                            OutlinedButton::new(
                                Some(Listener::new(move |app| {
                                    refresh_kadena_action(app, e_ref.clone());
                                })),
                                Some(
                                    Row::new()
                                        .main_axis_size(waft::MainAxisSize::Min)
                                        .spacing(6.0)
                                        .children([
                                            Icon::new(Some(Icons::refresh()))
                                                .size(16.0)
                                                .into_widget(),
                                            Text::new(if snap.kadena_loading {
                                                "Refreshing..."
                                            } else {
                                                "Refresh Balances"
                                            })
                                            .into_widget(),
                                        ]),
                                ),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        );

        let account_section = section_card_icon(
            Icons::key(),
            ACCENT_INDIGO,
            "Wallet Address & Signing Key",
            Some("Derived locally via SLIP-0010 m/44'/626'/0'"),
            Column::new()
                .spacing(8.0)
                .children([
                    CopyableRow {
                        label: "Kadena Account (Chain 1)".to_owned(),
                        value: account.clone(),
                        copy_label: "k: account".to_owned(),
                    }
                    .into_widget(),
                    CopyableRow {
                        label: "Ed25519 Public Key".to_owned(),
                        value: pubkey,
                        copy_label: "public key".to_owned(),
                    }
                    .into_widget(),
                ])
                .into_widget(),
        );

        let tx_banner: Vec<WidgetRef> = snap
            .pending_tx_status
            .as_ref()
            .map(|status| {
                vec![
                    Container::new()
                        .padding(EdgeInsets::all(12.0))
                        .decoration(
                            BoxDecoration::new()
                                .color(if dark {
                                    scheme.surface_container_high()
                                } else {
                                    waft::Color::new(0xFFF1F5F9)
                                })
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
                                .spacing(4.0)
                                .children([
                                    Text::new(
                                        snap.pending_tx_label
                                            .as_deref()
                                            .unwrap_or("Kadena Transaction"),
                                    )
                                    .style(TextStyle::new().font_weight(FontWeight::W600))
                                    .into_widget(),
                                    Text::new(status)
                                        .style(TextStyle::new().font_size(12.0).color(cyan))
                                        .into_widget(),
                                ]),
                        )
                        .into_widget(),
                ]
            })
            .unwrap_or_default();

        let to_c = to_ctrl.clone();
        let amt_c = amt_ctrl.clone();
        let e_send = entity.clone();

        let token_toggle = SegmentedButton::new(
            vec![
                ButtonSegment::new(0usize)
                    .icon(Icon::new(Some(Icons::token())))
                    .label(Text::new("Send CFLY")),
                ButtonSegment::new(1usize)
                    .icon(Icon::new(Some(Icons::currency_exchange())))
                    .label(Text::new("Send KDA")),
            ],
            vec![if send_cfly { 0 } else { 1 }],
        )
        .on_selection_changed(move |app: &mut App, sel: Vec<usize>| {
            if let Some(idx) = sel.first().copied() {
                self.set_state(app, |st| st.send_cfly = idx == 0);
            }
        })
        .into_widget();

        let _ = Divider::new();

        let send_section = section_card_icon(
            Icons::send(),
            ACCENT_CYAN,
            "Send Tokens (Chain 1)",
            Some("Protected by PIN confirmation before signing with your local Ed25519 key."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children(
                    [
                        vec![
                            token_toggle,
                            TextField::new()
                                .controller(to_ctrl.erase())
                                .max_lines(Some(1))
                                .decoration(Some(
                                    InputDecoration::new()
                                        .label_text("Recipient k: account")
                                        .hint_text("k:...")
                                        .border(OutlineInputBorder::new()),
                                ))
                                .into_widget(),
                            TextField::new()
                                .controller(amt_ctrl.erase())
                                .max_lines(Some(1))
                                .decoration(Some(
                                    InputDecoration::new()
                                        .label_text(if send_cfly {
                                            "Amount (CFLY)"
                                        } else {
                                            "Amount (KDA)"
                                        })
                                        .hint_text("100.0")
                                        .border(OutlineInputBorder::new()),
                                ))
                                .into_widget(),
                            LayoutBuilder::new(move |_app, _ctx, constraints: AnyBoxConstraints| {
                                let to_c = to_c.clone();
                                let amt_c = amt_c.clone();
                                let e_send = e_send.clone();
                                let hint = Text::new(if send_cfly {
                                    "Zero-KDA gas covered by Cyberfly gas station"
                                } else {
                                    "Standard coin.GAS paid by sender"
                                })
                                .style(TextStyle::new().font_size(12.0).color(muted))
                                .into_widget();
                                let send_btn = FilledButton::new(
                                    Some(Listener::new(move |app| {
                                        let dest = to_c.text_value(app).trim().to_owned();
                                        let amount_res = amt_c.text_value(app).trim().parse::<f64>();
                                        let wallet_opt = app.read(&e_send).wallet.clone();
                                        let cfg = app.read(&e_send).kadena_config.clone();

                                        let Ok(amount) = amount_res else {
                                            app.update(&e_send, |s, cx| {
                                                s.last_error = Some("Enter a valid numeric amount.".to_owned());
                                                cx.notify();
                                            });
                                            return;
                                        };
                                        let Some(w) = wallet_opt else {
                                            return;
                                        };
                                        let symbol = if send_cfly { "CFLY" } else { "KDA" };
                                        let desc = format!(
                                            "Transfer {amount} {symbol} to {} on Chain 1?",
                                            short_id(&dest)
                                        );
                                        let e_confirm = e_send.clone();
                                        let to_clear = to_c.clone();
                                        let amt_clear = amt_c.clone();

                                        show_pin_confirm_dialog(
                                            app,
                                            context,
                                            e_send.clone(),
                                            format!("Sign {symbol} Transfer"),
                                            desc,
                                            move |app, _ctx| {
                                                let cmd = if send_cfly {
                                                    build_transfer_cfly_tx(&cfg, &w, &dest, amount)
                                                } else {
                                                    build_transfer_kda_tx(&cfg, &w, &dest, amount)
                                                };
                                                to_clear.set_text(app, "");
                                                amt_clear.set_text(app, "");
                                                submit_kadena_tx(
                                                    app,
                                                    e_confirm.clone(),
                                                    format!("Send {amount} {symbol}"),
                                                    cmd,
                                                );
                                            },
                                        );
                                    })),
                                    Some(
                                        Row::new()
                                            .main_axis_size(waft::MainAxisSize::Min)
                                            .spacing(6.0)
                                            .children([
                                                Icon::new(Some(Icons::send()))
                                                    .size(16.0)
                                                    .into_widget(),
                                                Text::new(if send_cfly {
                                                    "Send CFLY"
                                                } else {
                                                    "Send KDA"
                                                })
                                                .into_widget(),
                                            ]),
                                    ),
                                )
                                .into_widget();
                                if constraints.max_width.is_finite()
                                    && constraints.max_width >= 460.0
                                {
                                    Row::new()
                                        .main_axis_alignment(waft::MainAxisAlignment::SpaceBetween)
                                        .spacing(10.0)
                                        .cross_axis_alignment(CrossAxisAlignment::Center)
                                        .children([
                                            Expanded::new(hint).into_widget(),
                                            send_btn,
                                        ])
                                        .into_widget()
                                } else {
                                    Column::new()
                                        .cross_axis_alignment(CrossAxisAlignment::Start)
                                        .spacing(10.0)
                                        .children([hint, send_btn])
                                        .into_widget()
                                }
                            })
                            .into_widget(),
                        ],
                        tx_banner,
                    ]
                    .concat(),
                )
                .into_widget(),
        );

        page_scroll(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(14.0)
                .children([balances_section, account_section, send_section])
                .into_widget(),
        )
    }
}
