use cyberfly_core::models::BackendMode;
use waft::{App, Entity, IntoWidget, TextOverflow, TextStyle};
use waft_foundation::Listener;
use waft_material::{
    FilledButton, Icons, LinearProgressIndicator, ListTile, OutlinedButton, Theme,
};
use waft_widgets::{
    AnyBoxConstraints, BuildContext, Column, CrossAxisAlignment, Expanded, Icon, LayoutBuilder,
    Row, StatelessWidget, Text, WidgetRef, Wrap,
};

use crate::platform::embedded_p2p_supported;
use crate::screens::{page_scroll, show_qr_dialog};
use crate::state::{
    CyberflyAppState, refresh_kadena_action, refresh_remote_action, start_node_action,
    stop_node_action,
};
use crate::theme::{
    ACCENT_CYAN, ACCENT_INDIGO, CopyableRow, STATUS_AMBER, STATUS_GREEN, STATUS_RED,
    TransportRingGauge, empty_state, format_bytes, hero_card, metric_grid, section_card_icon,
    short_id, status_badge,
};

#[derive(Debug, Clone)]
pub struct HomeScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatelessWidget for HomeScreen {
    fn build(&self, app: &mut App, context: BuildContext) -> WidgetRef {
        let snap = app.read(&self.state).clone();
        let scheme = Theme::of(app, context).color_scheme.clone();
        let muted = scheme.on_surface_variant();

        let is_embedded =
            snap.settings.backend_mode == BackendMode::Embedded && embedded_p2p_supported();

        let status_color = if snap.node_action_busy {
            STATUS_AMBER
        } else if snap.node_status.is_running {
            STATUS_GREEN
        } else {
            STATUS_RED
        };
        let status_label = if snap.node_action_busy {
            "Starting / Updating"
        } else if snap.node_status.is_running {
            "Online"
        } else {
            "Offline"
        };

        let direct_count = snap
            .connection_paths
            .iter()
            .filter(|p| p.transport_kind.eq_ignore_ascii_case("Direct"))
            .count();
        let relay_count = snap
            .connection_paths
            .iter()
            .filter(|p| p.transport_kind.eq_ignore_ascii_case("Relay"))
            .count();

        let e_start = self.state.clone();
        let e_stop = self.state.clone();
        let e_refresh = self.state.clone();
        let ticket = snap.node_info.endpoint_ticket.clone().unwrap_or_default();
        let ticket_qr = ticket.clone();

        let subtitle_text = if snap.startup_progress.is_empty() {
            format!("Home Relay: {}", snap.node_info.relay_status)
        } else {
            snap.startup_progress.clone()
        };

        let mut hero_buttons: Vec<WidgetRef> = Vec::new();
        if is_embedded {
            if snap.node_status.is_running {
                hero_buttons.push(
                    OutlinedButton::new(
                        if snap.node_action_busy {
                            None
                        } else {
                            Some(Listener::new(move |app| {
                                stop_node_action(app, e_stop.clone());
                            }))
                        },
                        Some(
                            Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                                Icon::new(Some(Icons::stop_circle()))
                                    .size(16.0)
                                    .into_widget(),
                                Text::new("Stop Node").into_widget(),
                            ]),
                        ),
                    )
                    .into_widget(),
                );
            } else {
                hero_buttons.push(
                    FilledButton::new(
                        if snap.node_action_busy {
                            None
                        } else {
                            Some(Listener::new(move |app| {
                                start_node_action(app, e_start.clone());
                            }))
                        },
                        Some(
                            Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                                Icon::new(Some(Icons::play_arrow()))
                                    .size(16.0)
                                    .into_widget(),
                                Text::new("Start Node").into_widget(),
                            ]),
                        ),
                    )
                    .into_widget(),
                );
            }
        } else {
            hero_buttons.push(
                FilledButton::new(
                    if snap.node_action_busy {
                        None
                    } else {
                        Some(Listener::new(move |app| {
                            refresh_remote_action(app, e_refresh.clone());
                        }))
                    },
                    Some(
                        Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                            Icon::new(Some(Icons::refresh())).size(16.0).into_widget(),
                            Text::new("Refresh Remote").into_widget(),
                        ]),
                    ),
                )
                .into_widget(),
            );
        }
        if !ticket_qr.is_empty() {
            hero_buttons.push(
                OutlinedButton::new(
                    Some(Listener::new(move |app| {
                        show_qr_dialog(
                            app,
                            context,
                            "Node EndpointTicket",
                            "Scan or copy to dial this node via Iroh 1.6.",
                            ticket_qr.clone(),
                        );
                    })),
                    Some(
                        Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                            Icon::new(Some(Icons::qr_code())).size(16.0).into_widget(),
                            Text::new("Ticket QR").into_widget(),
                        ]),
                    ),
                )
                .into_widget(),
            );
        }
        hero_buttons.push(
            OutlinedButton::new(
                Some(Listener::new({
                    let e = self.state.clone();
                    move |app| {
                        refresh_kadena_action(app, e.clone());
                    }
                })),
                Some(
                    Row::new()
                                .main_axis_size(waft::MainAxisSize::Min)
                                .spacing(6.0)
                                .children([
                        Icon::new(Some(Icons::sync())).size(16.0).into_widget(),
                        Text::new(if snap.kadena_loading {
                            "Syncing..."
                        } else {
                            "Sync Chain"
                        })
                        .into_widget(),
                    ]),
                ),
            )
            .into_widget(),
        );

        let status_controls = hero_card(
            Icons::hub(),
            if is_embedded {
                "Embedded Iroh 1.6 P2P Node"
            } else {
                "Remote Node Monitor (GraphQL)"
            },
            Some(&subtitle_text),
            Some(status_badge(status_label, status_color)),
            Wrap::new()
                .spacing(10.0)
                .run_spacing(10.0)
                .children(hero_buttons)
                .into_widget(),
        );

        let total_paths = direct_count + relay_count;
        let direct_ratio = if total_paths > 0 {
            direct_count as f64 / total_paths as f64
        } else {
            0.0
        };

        let metrics_section = section_card_icon(
            Icons::analytics(),
            ACCENT_CYAN,
            "Node & Transport Telemetry",
            Some("Live QUIC paths, relay status, storage, and Kadena rewards overview"),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(14.0)
                .children([
                    TransportRingGauge {
                        direct: direct_count,
                        relay: relay_count,
                        is_online: snap.node_status.is_running,
                        size: 72.0,
                    }
                    .into_widget(),
                    Column::new()
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(6.0)
                        .children([
                            Text::new(if total_paths > 0 {
                                format!("Direct QUIC Ratio: {:.0}%", direct_ratio * 100.0)
                            } else {
                                "Direct QUIC Ratio: waiting for peer traffic".to_owned()
                            })
                            .style(TextStyle::new().font_size(12.0).color(muted))
                            .into_widget(),
                            if snap.node_action_busy {
                                LinearProgressIndicator::new().into_widget()
                            } else {
                                LinearProgressIndicator::new()
                                    .value(direct_ratio)
                                    .color(STATUS_GREEN)
                                    .into_widget()
                            },
                        ])
                        .into_widget(),
                    metric_grid(vec![
                        (
                            "Connected Peers",
                            snap.node_status.connected_peers.to_string(),
                            ACCENT_CYAN,
                        ),
                        (
                            "Discovered Peers",
                            snap.node_status.discovered_peers.to_string(),
                            ACCENT_INDIGO,
                        ),
                        (
                            "Direct / Relay Paths",
                            format!("{direct_count} Direct / {relay_count} Relay"),
                            STATUS_GREEN,
                        ),
                        (
                            "QUIC Traffic",
                            format!(
                                "{} rx / {} tx",
                                format_bytes(snap.node_info.udp_rx_bytes),
                                format_bytes(snap.node_info.udp_tx_bytes)
                            ),
                            muted,
                        ),
                        (
                            "CRDT Keys / Storage",
                            format!(
                                "{} / {}",
                                snap.node_status.total_keys,
                                format_bytes(snap.node_status.storage_size_bytes)
                            ),
                            ACCENT_CYAN,
                        ),
                        (
                            "CFLY Balance",
                            snap.cfly_balance
                                .map(|v| format!("{v:.2} CFLY"))
                                .unwrap_or_else(|| "—".to_owned()),
                            STATUS_GREEN,
                        ),
                        (
                            "Crawl Mesh (Iroh)",
                            format!(
                                "{} tasks / {} sites",
                                snap.node_status.crawl_tasks_completed,
                                snap.node_status.crawl_domains_verified
                            ),
                            ACCENT_INDIGO,
                        ),
                    ]),
                ])
                .into_widget(),
        );

        let identity_section = section_card_icon(
            Icons::fingerprint(),
            ACCENT_INDIGO,
            "Node Identity & Address Ticket (Iroh 1.6)",
            Some("Share EndpointTicket for zero-config P2P dialing across NATs."),
            Column::new()
                .spacing(10.0)
                .children([
                    CopyableRow {
                        label: "Peer / Node ID".to_owned(),
                        value: snap.node_info.node_id.clone(),
                        copy_label: "Peer ID".to_owned(),
                    }
                    .into_widget(),
                    CopyableRow {
                        label: "Iroh EndpointTicket".to_owned(),
                        value: ticket,
                        copy_label: "EndpointTicket".to_owned(),
                    }
                    .into_widget(),
                    CopyableRow {
                        label: "Home Relay URL".to_owned(),
                        value: snap.node_info.relay_url.clone().unwrap_or_default(),
                        copy_label: "Home Relay URL".to_owned(),
                    }
                    .into_widget(),
                ])
                .into_widget(),
        );

        let paths_body: WidgetRef = if snap.connection_paths.is_empty() {
            empty_state(
                Icons::route(),
                "No Active QUIC Paths Yet",
                "Start the embedded node or dial any peer from Blobs & P2P to inspect live Direct vs Relay transport paths.",
            )
        } else {
            let tiles: Vec<WidgetRef> = snap
                .connection_paths
                .iter()
                .map(|p| {
                    let is_direct = p.transport_kind.eq_ignore_ascii_case("Direct");
                    let badge_color = if is_direct { STATUS_GREEN } else { STATUS_AMBER };
                    ListTile::new()
                        .leading(
                            Icon::new(Some(if is_direct {
                                Icons::bolt()
                            } else {
                                Icons::cloud_queue()
                            }))
                            .color(badge_color),
                        )
                        .title(
                            Text::new(short_id(&p.remote_id))
                                .max_lines(1)
                                .overflow(TextOverflow::Ellipsis)
                                .style(TextStyle::new().font_size(13.0).font_family("monospace")),
                        )
                        .subtitle(Text::new(format!(
                            "ALPN: {} • {}",
                            p.alpn,
                            p.selected_addr.as_deref().unwrap_or("relay")
                        )))
                        .trailing(status_badge(
                            &format!(
                                "{}{}",
                                p.transport_kind,
                                p.rtt_ms
                                    .map(|r| format!(" · {r}ms"))
                                    .unwrap_or_default()
                            ),
                            badge_color,
                        ))
                        .into_widget()
                })
                .collect();
            Column::new()
                .children(ListTile::divide_tiles(app, Some(context), tiles, None))
                .into_widget()
        };

        let paths_section = section_card_icon(
            Icons::route(),
            STATUS_GREEN,
            "Active Iroh Connection Paths",
            Some("Inspected via Iroh 1.6 Connection::paths() & EndpointHooks"),
            paths_body,
        );

        let left_card = metrics_section;
        let right_card = identity_section;
        let middle_grid = LayoutBuilder::new(
            move |_app, _context, constraints: AnyBoxConstraints| {
                let width = constraints.max_width;
                if width.is_finite() && width >= 900.0 {
                    Row::new()
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(16.0)
                        .children([
                            Expanded::new(left_card.clone()).into_widget(),
                            Expanded::new(right_card.clone()).into_widget(),
                        ])
                        .into_widget()
                } else {
                    Column::new()
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(16.0)
                        .children([left_card.clone(), right_card.clone()])
                        .into_widget()
                }
            },
        )
        .into_widget();

        page_scroll(
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(16.0)
                .children([status_controls, middle_grid, paths_section])
                .into_widget(),
        )
    }
}
