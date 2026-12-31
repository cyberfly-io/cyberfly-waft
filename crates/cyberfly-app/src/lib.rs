#![feature(arbitrary_self_types)]

pub mod platform;
pub mod screens;
pub mod state;
pub mod theme;

use std::rc::Rc;

use cyberfly_core::models::{BackendMode, ThemePreference};
use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextStyle, WindowConfig, run_app_with,
};
use waft_foundation::Listener;
use waft_material::{
    AppBar, FloatingActionButton, IconButton, Icons, MaterialApp, NavigationDrawer,
    NavigationDrawerDestination, NavigationItemVerticalArrangement, NavigationSuiteColors,
    NavigationSuiteDestination, NavigationSuiteScaffold, NavigationSuiteType, Scaffold, Theme,
    WindowHeightSizeClass, WindowSizeClass, WindowWidthSizeClass, install_material_icon_font,
};
use waft_painting::EdgeInsetsGeometry;
use waft_rendering::MainAxisSize;
use waft_widgets::{
    BuildContext, Builder, Column, Container, CrossAxisAlignment, Expanded, Icon, IconData,
    MainAxisAlignment, Padding, PreferredSizeWidgetRef, Row, SafeArea, SizedBox, StatelessWidget,
    Text, WidgetRef,
};

use crate::platform::embedded_p2p_supported;
use crate::screens::blobs::BlobsScreen;
use crate::screens::console::ConsoleScreen;
use crate::screens::data::DataScreen;
use crate::screens::home::HomeScreen;
use crate::screens::onboarding::OnboardingScreen;
use crate::screens::settings::SettingsScreen;
use crate::screens::staking::StakingScreen;
use crate::screens::wallet::WalletScreen;
use crate::state::{
    CyberflyAppState, OnboardingStep, init_app_entity, refresh_remote_action,
    set_theme_preference, start_node_action, stop_node_action,
};
use crate::theme::{
    ACCENT_CYAN, STATUS_AMBER, STATUS_GREEN, STATUS_RED, dark_theme, light_theme,
    resolve_theme_mode, status_badge, with_alpha,
};

pub fn launch_app(app: &mut App) {
    let state = init_app_entity(app);
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    for embed in [true, false] {
        state::download_model(app, state.clone(), embed);
    }
    let root = CyberflyRoot { state }.into_widget();
    let window = WindowConfig {
        title: "Cyberfly Node".to_owned(),
        size: [1180.0, 760.0],
        ..WindowConfig::default()
    };
    run_app_with(app, root, window);
    install_material_icon_font(app);
}

#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
#[waft::main]
fn mobile_or_web_main(app: &mut App) {
    launch_app(app);
}

#[derive(Debug, Clone)]
struct CyberflyRoot {
    state: Entity<CyberflyAppState>,
}

impl StatelessWidget for CyberflyRoot {
    fn build(&self, app: &mut App, _context: BuildContext) -> WidgetRef {
        let light = Rc::new(light_theme(app));
        let dark = Rc::new(dark_theme(app));
        let theme_mode = resolve_theme_mode(app.read(&self.state).settings.theme);

        MaterialApp::new()
            .title("Cyberfly Node")
            .debug_show_checked_mode_banner(false)
            .theme(light)
            .dark_theme(dark)
            .theme_mode(theme_mode)
            .home(AppShell {
                state: self.state.clone(),
            })
            .into_widget()
    }
}

#[derive(Clone, Copy)]
struct NavDestination {
    index: usize,
    icon: fn() -> IconData,
    label: &'static str,
}

const DESTINATIONS: [NavDestination; 7] = [
    NavDestination {
        index: 0,
        icon: Icons::home,
        label: "Home",
    },
    NavDestination {
        index: 1,
        icon: Icons::account_balance_wallet,
        label: "Wallet",
    },
    NavDestination {
        index: 2,
        icon: Icons::dns,
        label: "Staking",
    },
    NavDestination {
        index: 3,
        icon: Icons::storage,
        label: "CRDT Data",
    },
    NavDestination {
        index: 4,
        icon: Icons::cloud_download,
        label: "Blobs & P2P",
    },
    NavDestination {
        index: 5,
        icon: Icons::terminal,
        label: "Console",
    },
    NavDestination {
        index: 6,
        icon: Icons::settings,
        label: "Settings",
    },
];

#[derive(Debug, Clone)]
struct AppShell {
    state: Entity<CyberflyAppState>,
}

impl AppShell {
    fn navigation_type(size_class: WindowSizeClass) -> NavigationSuiteType {
        if size_class.width == WindowWidthSizeClass::Compact
            || size_class.height == WindowHeightSizeClass::Compact
        {
            NavigationSuiteType::NavigationBar
        } else if size_class.width >= WindowWidthSizeClass::Large {
            NavigationSuiteType::NavigationDrawer
        } else {
            NavigationSuiteType::NavigationRail
        }
    }

    fn quick_fab(
        app: &mut App,
        context: BuildContext,
        state: &Entity<CyberflyAppState>,
        snap: &CyberflyAppState,
        extended: bool,
    ) -> WidgetRef {
        let color_scheme = Theme::of(app, context).color_scheme.clone();
        let is_embedded =
            snap.settings.backend_mode == BackendMode::Embedded && embedded_p2p_supported();

        let (label, icon, cb): (&'static str, IconData, Listener) = if is_embedded {
            if snap.node_status.is_running {
                let e = state.clone();
                (
                    "Stop Node",
                    Icons::stop_circle(),
                    Listener::new(move |app| stop_node_action(app, e.clone())),
                )
            } else {
                let e = state.clone();
                (
                    "Start Node",
                    Icons::play_arrow(),
                    Listener::new(move |app| start_node_action(app, e.clone())),
                )
            }
        } else {
            let e = state.clone();
            (
                "Sync Remote",
                Icons::refresh(),
                Listener::new(move |app| refresh_remote_action(app, e.clone())),
            )
        };

        let on_pressed = if snap.node_action_busy { None } else { Some(cb) };
        let button = if extended {
            FloatingActionButton::extended(on_pressed, Text::new(label)).icon(Icon::new(Some(icon)))
        } else {
            FloatingActionButton::new(on_pressed).child(Icon::new(Some(icon)).size(20.0))
        };

        let (bg, fg) = if snap.node_status.is_running {
            (
                color_scheme.tertiary_container(),
                color_scheme.on_tertiary_container(),
            )
        } else {
            (
                color_scheme.primary_container(),
                color_scheme.on_primary_container(),
            )
        };

        button
            .tooltip(label)
            .background_color(bg)
            .foreground_color(fg)
            .into_widget()
    }

    fn drawer_header(
        app: &mut App,
        context: BuildContext,
        state: &Entity<CyberflyAppState>,
        snap: &CyberflyAppState,
        close: Option<WidgetRef>,
    ) -> WidgetRef {
        let theme = Theme::of(app, context);
        let primary = theme.color_scheme.primary();
        let muted = theme.color_scheme.on_surface_variant();

        let mut title_row = vec![
            Row::new()
                .spacing(10.0)
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .children([
                    Container::new()
                        .padding(EdgeInsets::all(7.0))
                        .decoration(
                            BoxDecoration::new()
                                .color(with_alpha(primary, 32))
                                .border_radius(BorderRadius::circular(10.0))
                                .border(Border::all(
                                    with_alpha(primary, 110),
                                    1.0,
                                    BorderStyle::Solid,
                                    0.0,
                                )),
                        )
                        .child(Icon::new(Some(Icons::hub())).size(18.0).color(primary))
                        .into_widget(),
                    Column::new()
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(1.0)
                        .children([
                            Text::new("CYBERFLY")
                                .style(
                                    theme
                                        .text_theme
                                        .title_medium
                                        .clone()
                                        .unwrap_or_default()
                                        .color(primary),
                                )
                                .into_widget(),
                            Text::new("Iroh 1.6 • Kadena C1")
                                .style(TextStyle::new().font_size(11.0).color(muted))
                                .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        ];
        if let Some(btn) = close {
            title_row.push(btn);
        }

        Padding::new(EdgeInsetsGeometry::from_ltrb(16.0, 16.0, 16.0, 12.0))
            .child(
                Column::new()
                    .main_axis_size(MainAxisSize::Min)
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(14.0)
                    .children([
                        Row::new()
                            .main_axis_alignment(MainAxisAlignment::SpaceBetween)
                            .cross_axis_alignment(CrossAxisAlignment::Center)
                            .children(title_row)
                            .into_widget(),
                        Self::quick_fab(app, context, state, snap, true),
                    ]),
            )
            .into_widget()
    }

    fn rail_header(
        state: Entity<CyberflyAppState>,
        snap: CyberflyAppState,
    ) -> WidgetRef {
        Builder::new(move |app: &mut App, context: BuildContext| {
            Padding::new(EdgeInsets::all(8.0))
                .child(Self::quick_fab(app, context, &state, &snap, false))
                .into_widget()
        })
        .into_widget()
    }

    fn modal_drawer(
        selected: usize,
        state: Entity<CyberflyAppState>,
        snap: CyberflyAppState,
    ) -> WidgetRef {
        Builder::new(move |app: &mut App, context: BuildContext| {
            let close = IconButton::new(
                Some(Listener::new(move |app: &mut App| {
                    Scaffold::of(app, context).close_drawer(app);
                })),
                Icon::new(Some(Icons::menu_open())),
            )
            .tooltip("Close menu")
            .into_widget();

            let mut children = vec![Self::drawer_header(app, context, &state, &snap, Some(close))];
            children.extend(DESTINATIONS.iter().map(|dest| {
                NavigationDrawerDestination::new(
                    Icon::new(Some((dest.icon)())),
                    Text::new(dest.label),
                )
                .into_widget()
            }));
            children.push(SizedBox::new().height(16.0).into_widget());

            let e = state.clone();
            NavigationDrawer::new(children)
                .background_color(Theme::of(app, context).color_scheme.surface_container_low())
                .selected_index(Some(selected as i32))
                .on_destination_selected(Rc::new(move |app: &mut App, index: i32| {
                    Scaffold::of(app, context).close_drawer(app);
                    if let Some(dest) = DESTINATIONS.get(index as usize) {
                        let target = dest.index;
                        app.update(&e, |s, cx| {
                            s.nav_index = target;
                            cx.notify();
                        });
                    }
                }))
                .into_widget()
        })
        .into_widget()
    }

    fn status_banner(
        state: &Entity<CyberflyAppState>,
        text: &str,
        is_error: bool,
    ) -> WidgetRef {
        let accent = if is_error { STATUS_RED } else { STATUS_GREEN };
        let icon = if is_error {
            Icons::error_outline()
        } else {
            Icons::check_circle_outline()
        };
        let e = state.clone();

        Padding::new(EdgeInsets::from_ltrb(16.0, 12.0, 16.0, 0.0))
            .child(
                Container::new()
                    .padding(EdgeInsets::from_ltrb(14.0, 6.0, 6.0, 6.0))
                    .decoration(
                        BoxDecoration::new()
                            .color(with_alpha(accent, 28))
                            .border_radius(BorderRadius::circular(12.0))
                            .border(Border::all(
                                with_alpha(accent, 160),
                                1.0,
                                BorderStyle::Solid,
                                0.0,
                            )),
                    )
                    .child(
                        Row::new()
                            .spacing(10.0)
                            .cross_axis_alignment(CrossAxisAlignment::Center)
                            .children([
                                Icon::new(Some(icon)).size(18.0).color(accent).into_widget(),
                                Expanded::new(
                                    Text::new(text).style(TextStyle::new().font_size(12.5).color(accent)),
                                )
                                .into_widget(),
                                IconButton::new(
                                    Some(Listener::new(move |app| {
                                        app.update(&e, |s, cx| {
                                            if is_error {
                                                s.last_error = None;
                                            } else {
                                                s.last_notice = None;
                                            }
                                            cx.notify();
                                        });
                                    })),
                                    Icon::new(Some(Icons::close())).size(16.0).color(accent),
                                )
                                .tooltip("Dismiss")
                                .into_widget(),
                            ]),
                    ),
            )
            .into_widget()
    }
}

impl StatelessWidget for AppShell {
    fn build(&self, app: &mut App, context: BuildContext) -> WidgetRef {
        let snap = app.read(&self.state).clone();
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        if snap.show_inference {
            let scheme = Theme::of(app, context).color_scheme.clone();
            let e = self.state.clone();
            let back = IconButton::new(
                Some(Listener::new(move |app| {
                    app.update(&e, |s, cx| {
                        s.show_inference = false;
                        cx.notify();
                    });
                })),
                Icon::new(Some(Icons::arrow_back())),
            )
            .tooltip("Back")
            .into_widget();
            let inference_bar = AppBar::new()
                .title(
                    Text::new("Local Inference")
                        .style(TextStyle::new().font_size(18.0).font_weight(FontWeight::W700)),
                )
                .leading(back)
                .background_color(scheme.surface_container_low())
                .elevation(0.0)
                .scrolled_under_elevation(0.0);
            return Scaffold::new()
                .app_bar(PreferredSizeWidgetRef::new(inference_bar))
                .background_color(scheme.surface_container_lowest())
                .body(SafeArea::new(SettingsScreen {
                    inference_only: true,
                    state: self.state.clone(),
                }))
                .into_widget();
        }
        if snap.onboarding != OnboardingStep::Complete || snap.is_locked {
            let onboarding = OnboardingScreen {
                state: self.state.clone(),
            }
            .into_widget();
            return Scaffold::new()
                .body(SafeArea::new(onboarding))
                .into_widget();
        }

        let size_class = WindowSizeClass::of(app, context);
        let nav_type = Self::navigation_type(size_class);
        let color_scheme = Theme::of(app, context).color_scheme.clone();
        let selected = snap.nav_index.min(6);

        let next_theme = match snap.settings.theme {
            ThemePreference::Dark => ThemePreference::Light,
            ThemePreference::Light | ThemePreference::System => ThemePreference::Dark,
        };
        let theme_icon = if snap.settings.theme == ThemePreference::Light {
            Icons::dark_mode()
        } else {
            Icons::light_mode()
        };

        let page: WidgetRef = match selected {
            0 => HomeScreen {
                state: self.state.clone(),
            }
            .into_widget(),
            1 => WalletScreen {
                state: self.state.clone(),
            }
            .into_widget(),
            2 => StakingScreen {
                state: self.state.clone(),
            }
            .into_widget(),
            3 => DataScreen {
                state: self.state.clone(),
            }
            .into_widget(),
            4 => BlobsScreen {
                state: self.state.clone(),
            }
            .into_widget(),
            5 => ConsoleScreen {
                state: self.state.clone(),
            }
            .into_widget(),
            _ => SettingsScreen {
                inference_only: false,
                state: self.state.clone(),
            }
            .into_widget(),
        };

        let mut banner_children: Vec<WidgetRef> = Vec::new();
        if let Some(ref err) = snap.last_error {
            banner_children.push(Self::status_banner(&self.state, err, true));
        } else if let Some(ref notice) = snap.last_notice {
            banner_children.push(Self::status_banner(&self.state, notice, false));
        }
        banner_children.push(Expanded::new(page).into_widget());
        let main_pane = Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .children(banner_children)
            .into_widget();

        let compact_nav = nav_type == NavigationSuiteType::NavigationBar;
        let status_color = if snap.node_action_busy {
            STATUS_AMBER
        } else if snap.node_status.is_running {
            STATUS_GREEN
        } else {
            color_scheme.on_surface_variant()
        };
        let status_widget: WidgetRef = if compact_nav {
            Container::new()
                .width(9.0)
                .height(9.0)
                .decoration(
                    BoxDecoration::new()
                        .color(status_color)
                        .border_radius(BorderRadius::circular(999.0)),
                )
                .into_widget()
        } else if snap.node_action_busy {
            status_badge("Syncing", STATUS_AMBER)
        } else if snap.node_status.is_running {
            status_badge("Online", STATUS_GREEN)
        } else {
            status_badge("Offline", color_scheme.on_surface_variant())
        };

        let active_title = DESTINATIONS
            .get(selected)
            .map(|d| d.label)
            .unwrap_or("Cyberfly Node");

        let title_row = Row::new()
            .spacing(10.0)
            .main_axis_size(MainAxisSize::Min)
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .children([
                Container::new()
                    .padding(EdgeInsets::all(6.0))
                    .decoration(
                        BoxDecoration::new()
                            .color(with_alpha(ACCENT_CYAN, 36))
                            .border_radius(BorderRadius::circular(10.0))
                            .border(Border::all(
                                with_alpha(ACCENT_CYAN, 110),
                                1.0,
                                BorderStyle::Solid,
                                0.0,
                            )),
                    )
                    .child(Icon::new(Some(Icons::hub())).size(18.0).color(ACCENT_CYAN))
                    .into_widget(),
                Text::new(if nav_type == NavigationSuiteType::NavigationDrawer {
                    active_title
                } else {
                    "Cyberfly Node"
                })
                .style(TextStyle::new().font_size(17.0).font_weight(FontWeight::W700))
                .into_widget(),
                status_widget,
            ])
            .into_widget();

        let mut actions: Vec<WidgetRef> = Vec::new();
        if !compact_nav {
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            actions.push(
                IconButton::new(
                    Some(Listener::new({
                        let e = self.state.clone();
                        move |app| {
                            app.update(&e, |s, cx| {
                                s.show_inference = true;
                                cx.notify();
                            });
                        }
                    })),
                    Icon::new(Some(Icons::memory())),
                )
                .tooltip("Local Inference")
                .into_widget(),
            );
        }
        actions.push(
            IconButton::new(
                Some(Listener::new({
                    let e = self.state.clone();
                    move |app| set_theme_preference(app, &e, next_theme)
                })),
                Icon::new(Some(theme_icon)),
            )
            .tooltip("Toggle Theme")
            .into_widget(),
        );
        if !compact_nav {
            actions.push(
                IconButton::new(
                    Some(Listener::new({
                        let e = self.state.clone();
                        move |app| {
                            app.update(&e, |s, cx| {
                                s.is_locked = true;
                                cx.notify();
                            });
                        }
                    })),
                    Icon::new(Some(Icons::lock())),
                )
                .tooltip("Lock App")
                .into_widget(),
            );
        }

        let mut app_bar = AppBar::new()
            .title(title_row)
            .actions(actions)
            .background_color(color_scheme.surface_container_low())
            .elevation(0.0)
            .scrolled_under_elevation(0.0);

        if nav_type == NavigationSuiteType::NavigationBar {
            app_bar = app_bar.leading(
                Builder::new(|_app: &mut App, ctx: BuildContext| {
                    IconButton::new(
                        Some(Listener::new(move |app: &mut App| {
                            Scaffold::of(app, ctx).open_drawer(app);
                        })),
                        Icon::new(Some(Icons::menu())),
                    )
                    .tooltip("Open navigation menu")
                    .into_widget()
                })
                .into_widget(),
            );
        }

        let inner_scaffold = Scaffold::new()
            .app_bar(PreferredSizeWidgetRef::new(app_bar))
            .background_color(color_scheme.surface_container_lowest())
            .body(main_pane)
            .into_widget();

        let (suite_dests, suite_indices, suite_selected): (
            Vec<NavigationSuiteDestination>,
            Vec<usize>,
            usize,
        ) = if nav_type == NavigationSuiteType::NavigationBar {
            let mobile_indices = [0usize, 1, 2, 3, 6];
            let dests = mobile_indices
                .iter()
                .map(|&idx| {
                    let d = DESTINATIONS[idx];
                    NavigationSuiteDestination::new(Icon::new(Some((d.icon)())), d.label)
                })
                .collect();
            let sel = mobile_indices
                .iter()
                .position(|&idx| idx == selected)
                .unwrap_or(0);
            (dests, mobile_indices.to_vec(), sel)
        } else {
            let dests = DESTINATIONS
                .iter()
                .map(|d| NavigationSuiteDestination::new(Icon::new(Some((d.icon)())), d.label))
                .collect();
            (dests, (0..DESTINATIONS.len()).collect(), selected)
        };

        let primary_action = match nav_type {
            NavigationSuiteType::NavigationRail => {
                Self::rail_header(self.state.clone(), snap.clone())
            }
            NavigationSuiteType::NavigationDrawer => {
                Self::drawer_header(app, context, &self.state, &snap, None)
            }
            _ => Self::quick_fab(app, context, &self.state, &snap, true),
        };

        let arrangement = if size_class.height >= WindowHeightSizeClass::Medium {
            NavigationItemVerticalArrangement::Center
        } else {
            NavigationItemVerticalArrangement::Top
        };

        let e_nav = self.state.clone();
        let suite = NavigationSuiteScaffold::new(suite_dests, inner_scaffold)
            .navigation_suite_type(nav_type)
            .selected_index(suite_selected)
            .on_destination_selected(Rc::new(move |app: &mut App, pos: usize| {
                if let Some(&target) = suite_indices.get(pos) {
                    app.update(&e_nav, |s, cx| {
                        s.nav_index = target;
                        cx.notify();
                    });
                }
            }))
            .navigation_suite_colors(NavigationSuiteColors {
                navigation_bar_container_color: Some(color_scheme.surface_container_low()),
                navigation_rail_container_color: Some(color_scheme.surface_container_low()),
                navigation_drawer_container_color: Some(color_scheme.surface_container_low()),
                ..NavigationSuiteColors::default()
            })
            .navigation_item_vertical_arrangement(arrangement)
            .primary_action(primary_action);

        Scaffold::new()
            .drawer(Self::modal_drawer(selected, self.state.clone(), snap))
            .background_color(color_scheme.surface_container_low())
            .body(SafeArea::new(suite))
            .into_widget()
    }
}
