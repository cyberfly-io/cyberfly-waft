use cyberfly_core::kadena::{
    MIN_STAKE_CFLY, build_activate_node_tx, build_claim_reward_tx, build_create_node_tx,
    build_stake_tx, build_unstake_tx, parse_kadena_number,
};
use serde_json::Value;
use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextEditingControllerLeaf, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    Card, FilledButton, Icons, InputDecoration, LinearProgressIndicator, OutlineInputBorder,
    OutlinedButton, TextButton, TextField, Theme,
};
use waft_widgets::{
    BuildContext, Column, Container, CrossAxisAlignment, Expanded, Icon, MainAxisAlignment, Row,
    SizedBox, State, StateData, StatefulWidget, Text, TextEditingController, WidgetRef, Wrap,
    state_accessors,
};

use crate::screens::{page_scroll, show_pin_confirm_dialog};
use crate::state::{
    CyberflyAppState, dial_peer_action, format_countdown, refresh_kadena_action, submit_kadena_tx,
};
use crate::theme::{
    ACCENT_CYAN, ACCENT_INDIGO, STATUS_AMBER, STATUS_GREEN, STATUS_RED, adaptive_accent, empty_state,
    hero_card, metric_grid, section_card_icon, short_id, status_badge,
};

#[derive(Debug, Clone)]
pub struct StakingScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for StakingScreen {
    type State = StakingScreenState;

    fn create_state(&self) -> Self::State {
        StakingScreenState {
            state: StateData::new(),
            search_ctrl: None,
            multiaddr_ctrl: None,
        }
    }
}

pub struct StakingScreenState {
    state: StateData<StakingScreen>,
    search_ctrl: Option<Ref<TextEditingController>>,
    multiaddr_ctrl: Option<Ref<TextEditingController>>,
}

impl State for StakingScreenState {
    type Widget = StakingScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let s = TextEditingController::new(app);
        let m = TextEditingController::new(app);
        let st = app.get_mut(self);
        st.search_ctrl = Some(s);
        st.multiaddr_ctrl = Some(m);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        let ctrls = {
            let st = app.get_mut(self);
            [st.search_ctrl.take(), st.multiaddr_ctrl.take()]
        };
        for c in ctrls.into_iter().flatten() {
            c.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        let search_ctrl = app.get(self).search_ctrl.clone().expect("search");
        let multi_ctrl = app.get(self).multiaddr_ctrl.clone().expect("multiaddr");
        let now_secs = chrono::Utc::now().timestamp();

        let stats_section = hero_card(
            Icons::dns(),
            "Cyberfly Network Staking Overview",
            Some("Global Kadena smart contract statistics (`free.cyberfly_node`)"),
            snap.apy
                .map(|a| status_badge(&format!("{a:.2}% APY"), STATUS_GREEN)),
            Column::new()
                .spacing(10.0)
                .children([
                    metric_grid(vec![
                        (
                            "Current APY",
                            snap.apy
                                .map(|a| format!("{a:.2}%"))
                                .unwrap_or_else(|| "—".to_owned()),
                            STATUS_GREEN,
                        ),
                        (
                            "Total Stakes",
                            snap.stake_stats
                                .as_ref()
                                .map(|s| s.total_stakes.to_string())
                                .unwrap_or_else(|| "—".to_owned()),
                            ACCENT_CYAN,
                        ),
                        (
                            "Total CFLY Staked",
                            snap.stake_stats
                                .as_ref()
                                .map(|s| format!("{:.0}", s.total_staked_amount))
                                .unwrap_or_else(|| "—".to_owned()),
                            ACCENT_INDIGO,
                        ),
                        (
                            "Min Stake Req.",
                            format!("{MIN_STAKE_CFLY:.0} CFLY"),
                            STATUS_AMBER,
                        ),
                    ]),
                    OutlinedButton::new(
                        Some(Listener::new({
                            let e = entity.clone();
                            move |app| refresh_kadena_action(app, e.clone())
                        })),
                        Some(
                            Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                                    Icon::new(Some(Icons::refresh())).size(16.0).into_widget(),
                                    Text::new("Refresh On-Chain Data").into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        );

        let peer_id = snap.active_peer_id();
        let my_node_card = Self::build_my_node_card(
            app,
            context,
            &entity,
            &snap,
            peer_id.as_deref(),
            &multi_ctrl,
            now_secs,
        );

        let query = search_ctrl.text_value(app).trim().to_ascii_lowercase();
        let filtered: Vec<&Value> = snap
            .active_nodes
            .iter()
            .filter(|v| {
                if query.is_empty() {
                    return true;
                }
                v.to_string().to_ascii_lowercase().contains(&query)
            })
            .take(40)
            .collect();

        let scheme = &Theme::of(app, context).color_scheme;
        let row_bg = scheme.surface_container();
        let row_border = scheme.outline_variant();
        let muted = scheme.on_surface_variant();

        let node_rows: Vec<WidgetRef> = if filtered.is_empty() {
            vec![empty_state(
                Icons::dns(),
                "No Active Network Nodes Found",
                "Refresh on-chain data or clear your Peer ID search filter.",
            )]
        } else {
            filtered
                .into_iter()
                .map(|val| {
                    let pid = val
                        .get("peer_id")
                        .or_else(|| val.get("peerId"))
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_owned();
                    let status = val
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("active")
                        .to_owned();
                    let multi = val
                        .get("multiaddr")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let staked = parse_kadena_number(val.get("amount"))
                        .map(|a| format!("{a:.0} CFLY"))
                        .unwrap_or_else(|| "active".to_owned());

                    let pid_dial = pid.clone();
                    let pid_sel = pid.clone();
                    let e_dial = entity.clone();
                    let e_sel = entity.clone();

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
                            Row::new()
                                .main_axis_alignment(MainAxisAlignment::SpaceBetween)
                                .spacing(8.0)
                                .children([
                                    Expanded::new(
                                        Column::new()
                                            .cross_axis_alignment(CrossAxisAlignment::Start)
                                            .spacing(3.0)
                                            .children([
                                                Text::new(short_id(&pid))
                                                    .style(
                                                        TextStyle::new()
                                                            .font_family("monospace")
                                                            .font_weight(FontWeight::W600),
                                                    )
                                                    .into_widget(),
                                                Text::new(if multi.is_empty() {
                                                    format!("Status: {status} • {staked}")
                                                } else {
                                                    format!("{status} • {}", short_id(&multi))
                                                })
                                                .style(
                                                    TextStyle::new()
                                                        .font_size(12.0)
                                                        .color(muted),
                                                )
                                                .into_widget(),
                                            ]),
                                    )
                                    .into_widget(),
                                    Row::new()
                                        .spacing(6.0)
                                        .children([
                                            OutlinedButton::new(
                                                Some(Listener::new(move |app| {
                                                    dial_peer_action(
                                                        app,
                                                        e_dial.clone(),
                                                        pid_dial.clone(),
                                                    );
                                                })),
                                                Some(Text::new("Dial")),
                                            )
                                            .into_widget(),
                                            TextButton::new(
                                                Some(Listener::new(move |app| {
                                                    app.update(&e_sel, |s, cx| {
                                                        s.selected_network_peer =
                                                            Some(pid_sel.clone());
                                                        cx.notify();
                                                    });
                                                })),
                                                Some(Text::new("Inspect")),
                                            )
                                            .into_widget(),
                                        ])
                                        .into_widget(),
                                ]),
                        )
                        .into_widget()
                })
                .collect()
        };

        let mut dir_children = vec![
            TextField::new()
                .controller(search_ctrl.erase())
                .max_lines(Some(1))
                .decoration(Some(
                    InputDecoration::new()
                        .label_text("Filter nodes by Peer ID or address")
                        .border(OutlineInputBorder::new()),
                ))
                .into_widget(),
        ];
        if let Some(ref sel_pid) = snap.selected_network_peer
            && let Some(found) = snap.active_nodes.iter().find(|v| {
                v.get("peer_id")
                    .or_else(|| v.get("peerId"))
                    .and_then(Value::as_str)
                    == Some(sel_pid.as_str())
            })
        {
            dir_children.push(
                Card::filled()
                    .child(
                        Column::new()
                            .cross_axis_alignment(CrossAxisAlignment::Start)
                            .spacing(6.0)
                            .children([
                                Row::new()
                                    .main_axis_alignment(MainAxisAlignment::SpaceBetween)
                                    .children([
                                        Text::new("Selected Node Details")
                                            .style(TextStyle::new().font_weight(FontWeight::W600))
                                            .into_widget(),
                                        TextButton::new(
                                            Some(Listener::new({
                                                let e = entity.clone();
                                                move |app| {
                                                    app.update(&e, |s, cx| {
                                                        s.selected_network_peer = None;
                                                        cx.notify();
                                                    });
                                                }
                                            })),
                                            Some(Text::new("Close")),
                                        )
                                        .into_widget(),
                                    ])
                                    .into_widget(),
                                Text::new(
                                    serde_json::to_string_pretty(found)
                                        .unwrap_or_else(|_| found.to_string()),
                                )
                                .style(TextStyle::new().font_family("monospace").font_size(11.0))
                                .into_widget(),
                            ]),
                    )
                    .into_widget(),
            );
        }
        dir_children.extend(node_rows);

        let directory_section = section_card_icon(
            Icons::public(),
            ACCENT_INDIGO,
            &format!("Active Network Nodes ({})", snap.active_nodes.len()),
            Some("Directory synced from Chainweb"),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children(dir_children)
                .into_widget(),
        );

        page_scroll(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(14.0)
                .children([stats_section, my_node_card, directory_section])
                .into_widget(),
        )
    }
}

impl StakingScreenState {
    fn build_my_node_card(
        app: &mut App,
        context: BuildContext,
        entity: &Entity<CyberflyAppState>,
        snap: &CyberflyAppState,
        peer_id: Option<&str>,
        multi_ctrl: &Ref<TextEditingController>,
        now_secs: i64,
    ) -> WidgetRef {
        let scheme = Theme::of(app, context).color_scheme.clone();
        let muted = scheme.on_surface_variant();
        let cyan = adaptive_accent(ACCENT_CYAN, &scheme);
        let green = adaptive_accent(STATUS_GREEN, &scheme);
        let Some(pid) = peer_id else {
            return section_card_icon(
                Icons::verified_user(),
                STATUS_AMBER,
                "My Staked Node",
                Some("Start your node or wait for Chainweb account-nodes sync."),
                Text::new("No local or registered Peer ID available yet.")
                    .style(TextStyle::new().color(muted))
                    .into_widget(),
            );
        };

        let is_active = snap
            .my_node_reg
            .as_ref()
            .map(|r| r.is_active())
            .unwrap_or(false);
        let is_staked = snap.my_node_stake.as_ref().map(|s| s.active).unwrap_or(false);
        let reward_amt = snap
            .my_node_reward
            .as_ref()
            .map(|r| r.reward)
            .unwrap_or(0.0);
        let countdown_secs = snap
            .my_node_stake
            .as_ref()
            .map(|s| s.seconds_until_next_claim(now_secs))
            .unwrap_or(0);
        let can_claim = is_staked && countdown_secs == 0 && reward_amt > 0.0;

        let pid_owned = pid.to_owned();
        let cfg = snap.kadena_config.clone();

        let actions = Wrap::new()
            .spacing(8.0)
            .run_spacing(8.0)
            .children([
                if snap.my_node_reg.is_none() {
                    FilledButton::new(
                        Some(Listener::new({
                            let e = entity.clone();
                            let pid_c = pid_owned.clone();
                            let cfg_c = cfg.clone();
                            let w_opt = snap.wallet.clone();
                            let m_c = multi_ctrl.clone();
                            move |app| {
                                let Some(w) = w_opt.clone() else { return };
                                let raw_m = m_c.text_value(app).trim().to_owned();
                                let multiaddr = if raw_m.is_empty() {
                                    format!("/ip4/0.0.0.0/tcp/31001/p2p/{pid_c}")
                                } else {
                                    raw_m
                                };
                                let e_ok = e.clone();
                                let p_ok = pid_c.clone();
                                let c_ok = cfg_c.clone();
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Register Node On-Chain",
                                    format!("Create node {} on Kadena Chain 1?", short_id(&pid_c)),
                                    move |app, _| {
                                        let cmd = build_create_node_tx(&c_ok, &w, &p_ok, &multiaddr);
                                        submit_kadena_tx(app, e_ok.clone(), "Create Node".to_owned(), cmd);
                                    },
                                );
                            }
                        })),
                        Some(Text::new("Register Node")),
                    )
                    .into_widget()
                } else if !is_active {
                    FilledButton::tonal(
                        Some(Listener::new({
                            let e = entity.clone();
                            let pid_c = pid_owned.clone();
                            let cfg_c = cfg.clone();
                            let w_opt = snap.wallet.clone();
                            let m_c = multi_ctrl.clone();
                            move |app| {
                                let Some(w) = w_opt.clone() else { return };
                                let raw_m = m_c.text_value(app).trim().to_owned();
                                let multiaddr = if raw_m.is_empty() {
                                    format!("/ip4/0.0.0.0/tcp/31001/p2p/{pid_c}")
                                } else {
                                    raw_m
                                };
                                let e_ok = e.clone();
                                let p_ok = pid_c.clone();
                                let c_ok = cfg_c.clone();
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Activate Node",
                                    format!("Reactivate node {}?", short_id(&pid_c)),
                                    move |app, _| {
                                        let cmd =
                                            build_activate_node_tx(&c_ok, &w, &p_ok, &multiaddr);
                                        submit_kadena_tx(app, e_ok.clone(), "Activate Node".to_owned(), cmd);
                                    },
                                );
                            }
                        })),
                        Some(Text::new("Activate Node")),
                    )
                    .into_widget()
                } else {
                    SizedBox::new().into_widget()
                },
                if !is_staked {
                    FilledButton::new(
                        Some(Listener::new({
                            let e = entity.clone();
                            let pid_c = pid_owned.clone();
                            let cfg_c = cfg.clone();
                            let w_opt = snap.wallet.clone();
                            move |app| {
                                let Some(w) = w_opt.clone() else { return };
                                let e_ok = e.clone();
                                let p_ok = pid_c.clone();
                                let c_ok = cfg_c.clone();
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Stake 50,000 CFLY",
                                    format!(
                                        "Stake {MIN_STAKE_CFLY:.0} CFLY on node {}?",
                                        short_id(&pid_c)
                                    ),
                                    move |app, _| {
                                        let cmd = build_stake_tx(&c_ok, &w, &p_ok);
                                        submit_kadena_tx(app, e_ok.clone(), "Stake 50,000 CFLY".to_owned(), cmd);
                                    },
                                );
                            }
                        })),
                        Some(Text::new("Stake 50,000 CFLY")),
                    )
                    .into_widget()
                } else {
                    OutlinedButton::new(
                        Some(Listener::new({
                            let e = entity.clone();
                            let pid_c = pid_owned.clone();
                            let cfg_c = cfg.clone();
                            let w_opt = snap.wallet.clone();
                            move |app| {
                                let Some(w) = w_opt.clone() else { return };
                                let e_ok = e.clone();
                                let p_ok = pid_c.clone();
                                let c_ok = cfg_c.clone();
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Unstake Node",
                                    format!("Unstake CFLY from {}?", short_id(&pid_c)),
                                    move |app, _| {
                                        let cmd = build_unstake_tx(&c_ok, &w, &p_ok);
                                        submit_kadena_tx(app, e_ok.clone(), "Unstake Node".to_owned(), cmd);
                                    },
                                );
                            }
                        })),
                        Some(Text::new("Unstake")),
                    )
                    .into_widget()
                },
                FilledButton::tonal(
                    if can_claim {
                        Some(Listener::new({
                            let e = entity.clone();
                            let pid_c = pid_owned.clone();
                            let cfg_c = cfg.clone();
                            let w_opt = snap.wallet.clone();
                            move |app| {
                                let Some(w) = w_opt.clone() else { return };
                                let e_ok = e.clone();
                                let p_ok = pid_c.clone();
                                let c_ok = cfg_c.clone();
                                show_pin_confirm_dialog(
                                    app,
                                    context,
                                    e.clone(),
                                    "Claim Staking Rewards",
                                    format!("Claim {reward_amt:.4} CFLY reward?"),
                                    move |app, _| {
                                        let cmd = build_claim_reward_tx(&c_ok, &w, &p_ok);
                                        submit_kadena_tx(app, e_ok.clone(), "Claim Rewards".to_owned(), cmd);
                                    },
                                );
                            }
                        }))
                    } else {
                        None
                    },
                    Some(Text::new(if can_claim {
                        format!("Claim {reward_amt:.2} CFLY")
                    } else {
                        "Claim Rewards".to_owned()
                    })),
                )
                .into_widget(),
            ])
            .into_widget();

        section_card_icon(
            Icons::verified_user(),
            if is_staked { STATUS_GREEN } else { ACCENT_CYAN },
            "My Staked Node",
            Some(&format!("Peer ID: {}", short_id(&pid_owned))),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    Row::new()
                        .spacing(8.0)
                        .children([
                            status_badge(
                                if is_active { "Node Active" } else { "Not Registered / Inactive" },
                                if is_active { STATUS_GREEN } else { STATUS_AMBER },
                            ),
                            status_badge(
                                if is_staked { "Staked" } else { "Unstaked" },
                                if is_staked { ACCENT_CYAN } else { STATUS_RED },
                            ),
                        ])
                        .into_widget(),
                    metric_grid(vec![
                        (
                            "Staked Amount",
                            snap.my_node_stake
                                .as_ref()
                                .and_then(|s| s.amount)
                                .map(|a| format!("{a:.0} CFLY"))
                                .unwrap_or_else(|| "0 CFLY".to_owned()),
                            ACCENT_CYAN,
                        ),
                        (
                            "Claimable Reward",
                            format!("{reward_amt:.4} CFLY"),
                            STATUS_GREEN,
                        ),
                        (
                            "Next Claim Window",
                            if is_staked {
                                format_countdown(countdown_secs)
                            } else {
                                "Requires active stake".to_owned()
                            },
                            STATUS_AMBER,
                        ),
                    ]),
                    if is_staked {
                        let epoch_progress = (1.0 - (countdown_secs as f64 / 21_600.0)).clamp(0.0, 1.0);
                        LinearProgressIndicator::new()
                            .value(epoch_progress)
                            .color(if can_claim { green } else { cyan })
                            .into_widget()
                    } else {
                        SizedBox::new().into_widget()
                    },
                    TextField::new()
                        .controller(multi_ctrl.erase())
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Optional multiaddr / EndpointTicket for registration")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    actions,
                ])
                .into_widget(),
        )
    }
}
