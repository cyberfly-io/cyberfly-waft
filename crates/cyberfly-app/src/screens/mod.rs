pub mod blobs;
pub mod console;
pub mod data;
pub mod home;
pub mod onboarding;
pub mod settings;
pub mod staking;
pub mod wallet;

use std::rc::Rc;

use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextAlign, TextEditingControllerLeaf, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    AlertDialog, FilledButton, InputDecoration, OutlineInputBorder, ShowDialog, TextButton,
    TextField, Theme, WindowSizeClass,
};
use waft_widgets::{
    BuildContext, Builder, Center, Column, Container, CrossAxisAlignment, MediaQuery, Navigator,
    Padding, SingleChildScrollView, SizedBox, State, StateData, StatefulWidget, Text,
    TextEditingController, WidgetRef, state_accessors,
};

use crate::state::{CyberflyAppState, verify_wallet_pin};
use crate::theme::{QrCodeWidget, STATUS_RED, adaptive_accent, copy_with_snack};

pub fn page_scroll(child: WidgetRef) -> WidgetRef {
    Builder::new(move |app: &mut App, context: BuildContext| {
        let margin = WindowSizeClass::of(app, context).width.margin();
        let window_w = MediaQuery::size_of(app, context).width();
        let avail = (window_w - margin * 2.0).clamp(0.0, 1080.0);
        let inner_width = if avail < 1.0 { 280.0 } else { avail };
        SingleChildScrollView::new()
            .child(
                Center::new().child(
                    Container::new()
                        .padding(EdgeInsets::from_ltrb(margin, margin, margin, margin + 16.0))
                        .child(SizedBox::new().width(inner_width).child(child.clone())),
                ),
            )
            .into_widget()
    })
    .into_widget()
}

pub fn show_qr_dialog(
    app: &mut App,
    context: BuildContext,
    title: impl Into<String>,
    subtitle: impl Into<String>,
    payload: impl Into<String>,
) {
    let title_s = title.into();
    let sub_s = subtitle.into();
    let payload_s = payload.into();
    ShowDialog::new(Rc::new(move |app, ctx| {
        let scheme = Theme::of(app, ctx).color_scheme.clone();
        let copy_val = payload_s.clone();
        AlertDialog::new()
            .title(Text::new(&title_s))
            .content(
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .spacing(12.0)
                    .children([
                        Text::new(&sub_s)
                            .text_align(TextAlign::Center)
                            .style(
                                TextStyle::new()
                                    .font_size(12.0)
                                    .color(scheme.on_surface_variant()),
                            )
                            .into_widget(),
                        QrCodeWidget::new(payload_s.clone(), 200.0).into_widget(),
                        Container::new()
                            .padding(EdgeInsets::all(10.0))
                            .decoration(
                                BoxDecoration::new()
                                    .color(scheme.surface_container_high())
                                    .border_radius(BorderRadius::circular(10.0))
                                    .border(Border::all(
                                        scheme.outline_variant(),
                                        1.0,
                                        BorderStyle::Solid,
                                        0.0,
                                    )),
                            )
                            .child(
                                Text::new(&payload_s)
                                    .max_lines(4)
                                    .text_align(TextAlign::Center)
                                    .style(
                                        TextStyle::new()
                                            .font_size(11.0)
                                            .font_family("monospace")
                                            .color(scheme.on_surface()),
                                    ),
                            )
                            .into_widget(),
                    ]),
            )
            .actions([
                TextButton::new(
                    Some(Listener::new(move |app| {
                        copy_with_snack(app, ctx, &copy_val, "value");
                    })),
                    Some(Text::new("Copy")),
                )
                .into_widget(),
                FilledButton::new(
                    Some(Listener::new(move |app| {
                        Navigator::pop(app, ctx, None);
                    })),
                    Some(Text::new("Close")),
                )
                .into_widget(),
            ])
            .into_widget()
    }))
    .show(app, context);
}

#[derive(Clone)]
pub struct PinConfirmAction(pub Rc<dyn Fn(&mut App, BuildContext)>);

impl std::fmt::Debug for PinConfirmAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PinConfirmAction")
    }
}

pub fn show_pin_confirm_dialog(
    app: &mut App,
    context: BuildContext,
    state: Entity<CyberflyAppState>,
    title: impl Into<String>,
    description: impl Into<String>,
    on_confirmed: impl Fn(&mut App, BuildContext) + 'static,
) {
    let title_s = title.into();
    let desc_s = description.into();
    let action = PinConfirmAction(Rc::new(on_confirmed));

    ShowDialog::new(Rc::new(move |_app, _ctx| {
        PinConfirmDialog {
            state: state.clone(),
            title: title_s.clone(),
            description: desc_s.clone(),
            on_confirmed: action.clone(),
        }
        .into_widget()
    }))
    .show(app, context);
}

#[derive(Debug, Clone)]
struct PinConfirmDialog {
    state: Entity<CyberflyAppState>,
    title: String,
    description: String,
    on_confirmed: PinConfirmAction,
}

impl StatefulWidget for PinConfirmDialog {
    type State = PinConfirmDialogState;

    fn create_state(&self) -> Self::State {
        PinConfirmDialogState {
            state: StateData::new(),
            pin_ctrl: None,
            error_msg: None,
        }
    }
}

struct PinConfirmDialogState {
    state: StateData<PinConfirmDialog>,
    pin_ctrl: Option<Ref<TextEditingController>>,
    error_msg: Option<String>,
}

impl State for PinConfirmDialogState {
    type Widget = PinConfirmDialog;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let ctrl = TextEditingController::new(app);
        app.get_mut(self).pin_ctrl = Some(ctrl);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        if let Some(ctrl) = app.get_mut(self).pin_ctrl.take() {
            ctrl.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let cfg = self.widget(app).clone();
        let ctrl = app.get(self).pin_ctrl.clone().expect("pin ctrl");
        let err = app.get(self).error_msg.clone();
        let scheme = Theme::of(app, context).color_scheme.clone();
        let error_color = adaptive_accent(STATUS_RED, &scheme);

        let mut children = vec![
            Text::new(&cfg.description)
                .style(
                    TextStyle::new()
                        .font_size(13.0)
                        .color(scheme.on_surface_variant()),
                )
                .into_widget(),
            Padding::new(EdgeInsets::only(0.0, 8.0, 0.0, 0.0))
                .child(
                    TextField::new()
                        .controller(ctrl.erase())
                        .obscure_text(true)
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Enter 6-digit PIN")
                                .border(OutlineInputBorder::new()),
                        )),
                )
                .into_widget(),
        ];

        if let Some(e) = err {
            children.push(
                Text::new(e)
                    .style(
                        TextStyle::new()
                            .font_size(12.0)
                            .font_weight(FontWeight::W600)
                            .color(error_color),
                    )
                    .into_widget(),
            );
        }

        let state_ent = cfg.state.clone();
        let on_ok = cfg.on_confirmed.clone();
        let ctrl_check = ctrl.clone();

        AlertDialog::new()
            .title(Text::new(&cfg.title))
            .content(
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(8.0)
                    .children(children),
            )
            .actions([
                TextButton::new(
                    Some(Listener::new(move |app| {
                        Navigator::pop(app, context, None);
                    })),
                    Some(Text::new("Cancel")),
                )
                .into_widget(),
                FilledButton::new(
                    Some(Listener::new(move |app| {
                        let pin = ctrl_check.text_value(app).trim().to_owned();
                        if verify_wallet_pin(app, &state_ent, &pin) {
                            Navigator::pop(app, context, None);
                            (on_ok.0)(app, context);
                        } else {
                            ctrl_check.set_text(app, "");
                            self.set_state(app, |st| {
                                st.error_msg = Some("Invalid PIN. Please try again.".to_owned());
                            });
                        }
                    })),
                    Some(Text::new("Confirm")),
                )
                .into_widget(),
            ])
            .into_widget()
    }
}
