use cyberfly_core::wallet::{preview_account, validate_mnemonic};
use waft::{
    App, Border, BorderRadius, BorderStyle, BoxDecoration, EdgeInsets, Entity, FontWeight,
    IntoWidget, TextEditingControllerLeaf, TextStyle,
};
use waft_foundation::{Handle, Listener, Ref};
use waft_material::{
    Card, FilledButton, Icons, InputDecoration, LinearProgressIndicator, OutlineInputBorder,
    OutlinedButton, TextButton, TextField,
};
use waft_widgets::{
    BuildContext, Center, Column, Container, CrossAxisAlignment, Icon, MainAxisAlignment, Padding,
    Row, SingleChildScrollView, SizedBox, State, StateData, StatefulWidget, Text,
    TextEditingController, WidgetRef, Wrap, state_accessors,
};

use crate::state::{
    CyberflyAppState, OnboardingStep, begin_create_wallet, complete_wallet_phrase,
    finish_onboarding, save_new_pin, unlock_with_pin,
};
use crate::theme::{
    ACCENT_CYAN, BORDER_SUBTLE, STATUS_GREEN, STATUS_RED, SURFACE_ELEVATED, TEXT_MUTED,
    copy_with_snack, section_card, with_alpha,
};

#[derive(Debug, Clone)]
pub struct OnboardingScreen {
    pub state: Entity<CyberflyAppState>,
}

impl StatefulWidget for OnboardingScreen {
    type State = OnboardingScreenState;

    fn create_state(&self) -> Self::State {
        OnboardingScreenState {
            state: StateData::new(),
            w1_ctrl: None,
            w2_ctrl: None,
            w3_ctrl: None,
            restore_ctrl: None,
            pin1_ctrl: None,
            pin2_ctrl: None,
            unlock_ctrl: None,
            local_error: None,
        }
    }
}

pub struct OnboardingScreenState {
    state: StateData<OnboardingScreen>,
    w1_ctrl: Option<Ref<TextEditingController>>,
    w2_ctrl: Option<Ref<TextEditingController>>,
    w3_ctrl: Option<Ref<TextEditingController>>,
    restore_ctrl: Option<Ref<TextEditingController>>,
    pin1_ctrl: Option<Ref<TextEditingController>>,
    pin2_ctrl: Option<Ref<TextEditingController>>,
    unlock_ctrl: Option<Ref<TextEditingController>>,
    local_error: Option<String>,
}

impl State for OnboardingScreenState {
    type Widget = OnboardingScreen;
    state_accessors!();

    fn init_state(self: Handle<Self>, app: &mut App) {
        let ctrls = (
            TextEditingController::new(app),
            TextEditingController::new(app),
            TextEditingController::new(app),
            TextEditingController::new(app),
            TextEditingController::new(app),
            TextEditingController::new(app),
            TextEditingController::new(app),
        );
        let st = app.get_mut(self);
        st.w1_ctrl = Some(ctrls.0);
        st.w2_ctrl = Some(ctrls.1);
        st.w3_ctrl = Some(ctrls.2);
        st.restore_ctrl = Some(ctrls.3);
        st.pin1_ctrl = Some(ctrls.4);
        st.pin2_ctrl = Some(ctrls.5);
        st.unlock_ctrl = Some(ctrls.6);
    }

    fn dispose(self: Handle<Self>, app: &mut App) {
        let ctrls = {
            let st = app.get_mut(self);
            [
                st.w1_ctrl.take(),
                st.w2_ctrl.take(),
                st.w3_ctrl.take(),
                st.restore_ctrl.take(),
                st.pin1_ctrl.take(),
                st.pin2_ctrl.take(),
                st.unlock_ctrl.take(),
            ]
        };
        for ctrl in ctrls.into_iter().flatten() {
            ctrl.handle().dispose(app);
        }
    }

    fn build(self: Handle<Self>, app: &mut App, context: BuildContext) -> WidgetRef {
        let entity = self.widget(app).state.clone();
        let snap = app.read(&entity).clone();
        let err_banner = app
            .get(self)
            .local_error
            .clone()
            .or_else(|| snap.last_error.clone());

        let body: WidgetRef = if snap.onboarding == OnboardingStep::Complete && snap.is_locked {
            self.build_lock_card(app, context, &entity)
        } else {
            match snap.onboarding {
                OnboardingStep::Welcome => Self::build_welcome(&entity),
                OnboardingStep::CreateWallet => self.build_create_wallet(app, context, &entity, &snap),
                OnboardingStep::RestoreWallet => self.build_restore_wallet(app, &entity),
                OnboardingStep::SetPin => self.build_set_pin(app, &entity),
                OnboardingStep::TermsAndStart => Self::build_terms(app, &entity, &snap),
                OnboardingStep::Complete => self.build_lock_card(app, context, &entity),
            }
        };

        let step_progress: Option<f64> = if snap.onboarding == OnboardingStep::Complete && snap.is_locked {
            None
        } else {
            match snap.onboarding {
                OnboardingStep::Welcome => Some(0.15),
                OnboardingStep::CreateWallet | OnboardingStep::RestoreWallet => Some(0.4),
                OnboardingStep::SetPin => Some(0.72),
                OnboardingStep::TermsAndStart => Some(1.0),
                OnboardingStep::Complete => None,
            }
        };

        let mut stack = vec![
            Container::new()
                .padding(EdgeInsets::all(16.0))
                .decoration(
                    BoxDecoration::new()
                        .color(with_alpha(ACCENT_CYAN, 22))
                        .border_radius(BorderRadius::circular(16.0))
                        .border(Border::all(
                            with_alpha(ACCENT_CYAN, 95),
                            1.0,
                            BorderStyle::Solid,
                            0.0,
                        )),
                )
                .child(
                    Row::new()
                        .spacing(12.0)
                        .cross_axis_alignment(CrossAxisAlignment::Center)
                        .children([
                            Container::new()
                                .padding(EdgeInsets::all(10.0))
                                .decoration(
                                    BoxDecoration::new()
                                        .color(with_alpha(ACCENT_CYAN, 40))
                                        .border_radius(BorderRadius::circular(12.0)),
                                )
                                .child(
                                    Icon::new(Some(Icons::hub()))
                                        .size(26.0)
                                        .color(ACCENT_CYAN),
                                )
                                .into_widget(),
                            Column::new()
                                .cross_axis_alignment(CrossAxisAlignment::Start)
                                .children([
                                    Text::new("Cyberfly Decentralized Node")
                                        .style(
                                            TextStyle::new()
                                                .font_size(20.0)
                                                .font_weight(FontWeight::W700),
                                        )
                                        .into_widget(),
                                    Text::new("Iroh 1.6 QUIC P2P + Kadena Chain 1 Wallet & Staking")
                                        .style(TextStyle::new().font_size(12.0).color(TEXT_MUTED))
                                        .into_widget(),
                                ])
                                .into_widget(),
                        ]),
                )
                .into_widget(),
        ];

        if let Some(p) = step_progress {
            stack.push(
                LinearProgressIndicator::new()
                    .value(p)
                    .color(ACCENT_CYAN)
                    .into_widget(),
            );
        }

        if let Some(err) = err_banner {
            stack.push(
                Container::new()
                    .padding(EdgeInsets::all(12.0))
                    .decoration(
                        BoxDecoration::new()
                            .border_radius(BorderRadius::circular(10.0))
                            .border(Border::all(STATUS_RED, 1.0, BorderStyle::Solid, 0.0)),
                    )
                    .child(Text::new(err).style(TextStyle::new().color(STATUS_RED)))
                    .into_widget(),
            );
        }
        stack.push(body);

        SingleChildScrollView::new()
            .child(
                Center::new().child(
                    Padding::new(EdgeInsets::all(20.0)).child(
                        SizedBox::new().width(640.0).child(
                            Column::new()
                                .cross_axis_alignment(CrossAxisAlignment::Start)
                                .spacing(16.0)
                                .children(stack),
                        ),
                    ),
                ),
            )
            .into_widget()
    }
}

impl OnboardingScreenState {
    fn build_welcome(entity: &Entity<CyberflyAppState>) -> WidgetRef {
        let e1 = entity.clone();
        let e2 = entity.clone();
        section_card(
            "Welcome to Cyberfly",
            Some("Create a Kadena SLIP-0010 wallet or restore an existing 12-word recovery phrase."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    Text::new("• Run an Iroh 1.6 P2P node right on Desktop, Mobile, or Web")
                        .into_widget(),
                    Text::new("• Manage Chain 1 KDA & CFLY tokens with your local keys")
                        .into_widget(),
                    Text::new("• Stake 50,000 CFLY, claim 6-hour rewards, and share BLAKE3 blobs")
                        .into_widget(),
                    Row::new()
                        .spacing(12.0)
                        .children([
                            FilledButton::new(
                                Some(Listener::new(move |app| {
                                    begin_create_wallet(app, &e1);
                                })),
                                Some(Text::new("Create New Wallet")),
                            )
                            .into_widget(),
                            OutlinedButton::new(
                                Some(Listener::new(move |app| {
                                    app.update(&e2, |s, cx| {
                                        s.onboarding = OnboardingStep::RestoreWallet;
                                        s.last_error = None;
                                        cx.notify();
                                    });
                                })),
                                Some(Text::new("Restore Seed Phrase")),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        )
    }

    fn build_create_wallet(
        self: Handle<Self>,
        app: &App,
        context: BuildContext,
        entity: &Entity<CyberflyAppState>,
        snap: &CyberflyAppState,
    ) -> WidgetRef {
        let phrase = snap.pending_mnemonic.clone().unwrap_or_default();
        let words: Vec<&str> = phrase.split_whitespace().collect();
        let st = app.get(self);
        let w1 = st.w1_ctrl.clone().expect("w1");
        let w2 = st.w2_ctrl.clone().expect("w2");
        let w3 = st.w3_ctrl.clone().expect("w3");

        let word_chips: Vec<WidgetRef> = words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                Container::new()
                    .padding(EdgeInsets::symmetric(10.0, 6.0))
                    .decoration(
                        BoxDecoration::new()
                            .color(SURFACE_ELEVATED)
                            .border_radius(BorderRadius::circular(8.0))
                            .border(Border::all(BORDER_SUBTLE, 1.0, BorderStyle::Solid, 0.0)),
                    )
                    .child(Text::new(format!("{}. {w}", i + 1)).style(
                        TextStyle::new().font_family("monospace").font_size(13.0),
                    ))
                    .into_widget()
            })
            .collect();

        let copy_phrase = phrase.clone();
        let idx = snap.verify_indices;
        let e_back = entity.clone();
        let e_next = entity.clone();

        section_card(
            "Step 1 — Save Your 12-Word Seed Phrase",
            Some("Write these 12 words down safely and confirm the highlighted positions below."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    Wrap::new().spacing(8.0).run_spacing(8.0).children(word_chips).into_widget(),
                    Row::new()
                        .spacing(8.0)
                        .children([
                            OutlinedButton::new(
                                Some(Listener::new(move |app| {
                                    copy_with_snack(app, context, &copy_phrase, "12-word phrase");
                                })),
                                Some(Text::new("Copy Phrase")),
                            )
                            .into_widget(),
                            TextButton::new(
                                Some(Listener::new(move |app| {
                                    begin_create_wallet(app, &e_back);
                                })),
                                Some(Text::new("Regenerate")),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                    Text::new("Verify 3 words to continue:")
                        .style(TextStyle::new().font_weight(FontWeight::W600))
                        .into_widget(),
                    Row::new()
                        .spacing(8.0)
                        .children([
                            SizedBox::new()
                                .width(150.0)
                                .child(
                                    TextField::new().controller(w1.erase()).decoration(Some(
                                        InputDecoration::new()
                                            .label_text(format!("Word #{}", idx[0] + 1))
                                            .border(OutlineInputBorder::new()),
                                    )),
                                )
                                .into_widget(),
                            SizedBox::new()
                                .width(150.0)
                                .child(
                                    TextField::new().controller(w2.erase()).decoration(Some(
                                        InputDecoration::new()
                                            .label_text(format!("Word #{}", idx[1] + 1))
                                            .border(OutlineInputBorder::new()),
                                    )),
                                )
                                .into_widget(),
                            SizedBox::new()
                                .width(150.0)
                                .child(
                                    TextField::new().controller(w3.erase()).decoration(Some(
                                        InputDecoration::new()
                                            .label_text(format!("Word #{}", idx[2] + 1))
                                            .border(OutlineInputBorder::new()),
                                    )),
                                )
                                .into_widget(),
                        ])
                        .into_widget(),
                    Row::new()
                        .main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .children([
                            TextButton::new(
                                Some(Listener::new({
                                    let e = entity.clone();
                                    move |app| {
                                        app.update(&e, |s, cx| {
                                            s.onboarding = OnboardingStep::Welcome;
                                            cx.notify();
                                        });
                                    }
                                })),
                                Some(Text::new("Back")),
                            )
                            .into_widget(),
                            FilledButton::new(
                                Some(Listener::new(move |app| {
                                    let words: Vec<String> = phrase
                                        .split_whitespace()
                                        .map(|s| s.to_ascii_lowercase())
                                        .collect();
                                    let g1 = w1.text_value(app).trim().to_ascii_lowercase();
                                    let g2 = w2.text_value(app).trim().to_ascii_lowercase();
                                    let g3 = w3.text_value(app).trim().to_ascii_lowercase();
                                    if words.len() == 12
                                        && words[idx[0]] == g1
                                        && words[idx[1]] == g2
                                        && words[idx[2]] == g3
                                    {
                                        self.set_state(app, |st| st.local_error = None);
                                        complete_wallet_phrase(app, &e_next, &phrase);
                                    } else {
                                        self.set_state(app, |st| {
                                            st.local_error = Some(
                                                "Verification words did not match your seed phrase.".to_owned(),
                                            );
                                        });
                                    }
                                })),
                                Some(Text::new("Verify & Continue")),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        )
    }

    fn build_restore_wallet(
        self: Handle<Self>,
        app: &App,
        entity: &Entity<CyberflyAppState>,
    ) -> WidgetRef {
        let ctrl = app.get(self).restore_ctrl.clone().expect("restore ctrl");
        let raw = ctrl.text_value(app).to_owned();
        let preview = if validate_mnemonic(&raw) {
            preview_account(&raw).ok()
        } else {
            None
        };
        let e_back = entity.clone();
        let e_next = entity.clone();

        section_card(
            "Step 1 — Restore Wallet",
            Some("Enter your 12-word BIP39 recovery phrase."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    TextField::new()
                        .controller(ctrl.erase())
                        .max_lines(Some(3))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("12-word recovery phrase")
                                .hint_text("word1 word2 ... word12")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    Text::new(
                        preview
                            .as_ref()
                            .map(|a| format!("Derived Kadena account: {a}"))
                            .unwrap_or_else(|| "Enter all 12 words to preview derived k: address".to_owned()),
                    )
                    .style(TextStyle::new().font_size(12.0).color(if preview.is_some() {
                        STATUS_GREEN
                    } else {
                        TEXT_MUTED
                    }))
                    .into_widget(),
                    Row::new()
                        .main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .children([
                            TextButton::new(
                                Some(Listener::new(move |app| {
                                    app.update(&e_back, |s, cx| {
                                        s.onboarding = OnboardingStep::Welcome;
                                        cx.notify();
                                    });
                                })),
                                Some(Text::new("Back")),
                            )
                            .into_widget(),
                            FilledButton::new(
                                Some(Listener::new(move |app| {
                                    let phrase = ctrl.text_value(app).trim().to_owned();
                                    if !validate_mnemonic(&phrase) {
                                        self.set_state(app, |st| {
                                            st.local_error = Some("Invalid 12-word BIP39 phrase.".to_owned());
                                        });
                                        return;
                                    }
                                    self.set_state(app, |st| st.local_error = None);
                                    complete_wallet_phrase(app, &e_next, &phrase);
                                })),
                                Some(Text::new("Restore Wallet")),
                            )
                            .into_widget(),
                        ])
                        .into_widget(),
                ])
                .into_widget(),
        )
    }

    fn build_set_pin(self: Handle<Self>, app: &App, entity: &Entity<CyberflyAppState>) -> WidgetRef {
        let p1 = app.get(self).pin1_ctrl.clone().expect("pin1");
        let p2 = app.get(self).pin2_ctrl.clone().expect("pin2");
        let e_next = entity.clone();

        section_card(
            "Step 2 — Set Security PIN",
            Some("Required for unlocking the app, exporting seed phrase, and signing Kadena transfers."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    TextField::new()
                        .controller(p1.erase())
                        .obscure_text(true)
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("PIN (6+ characters or digits)")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    TextField::new()
                        .controller(p2.erase())
                        .obscure_text(true)
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Confirm PIN")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    FilledButton::new(
                        Some(Listener::new(move |app| {
                            let a = p1.text_value(app).trim().to_owned();
                            let b = p2.text_value(app).trim().to_owned();
                            if a.len() < 4 {
                                self.set_state(app, |st| {
                                    st.local_error = Some("PIN must be at least 4 characters.".to_owned());
                                });
                                return;
                            }
                            if a != b {
                                self.set_state(app, |st| {
                                    st.local_error = Some("PIN entries do not match.".to_owned());
                                });
                                return;
                            }
                            self.set_state(app, |st| st.local_error = None);
                            if let Err(err) = save_new_pin(app, &e_next, &a) {
                                self.set_state(app, |st| st.local_error = Some(err.to_string()));
                            }
                        })),
                        Some(Text::new("Save PIN & Continue")),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        )
    }

    fn build_terms(
        _app: &App,
        entity: &Entity<CyberflyAppState>,
        snap: &CyberflyAppState,
    ) -> WidgetRef {
        let acct = snap
            .wallet
            .as_ref()
            .map(|w| w.account.as_str())
            .unwrap_or("k:...");
        let e_go = entity.clone();

        section_card(
            "Step 3 — Start Cyberfly Node",
            Some("Your wallet is saved locally. Accept operator terms to initialize your P2P node."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(10.0)
                .children([
                    Card::filled()
                        .child(
                            Padding::new(EdgeInsets::all(12.0)).child(
                                Column::new()
                                    .cross_axis_alignment(CrossAxisAlignment::Start)
                                    .spacing(4.0)
                                    .children([
                                        Text::new("Kadena Account")
                                            .style(
                                                TextStyle::new().font_size(12.0).color(TEXT_MUTED),
                                            )
                                            .into_widget(),
                                        Text::new(acct)
                                            .style(
                                                TextStyle::new()
                                                    .font_family("monospace")
                                                    .color(ACCENT_CYAN),
                                            )
                                            .into_widget(),
                                    ]),
                            ),
                        )
                        .into_widget(),
                    Text::new("• Keys and seed phrase never leave your device.")
                        .style(TextStyle::new().font_size(13.0))
                        .into_widget(),
                    Text::new("• Node participates in Iroh 1.6 QUIC / Gossip mesh and CRDT sync.")
                        .style(TextStyle::new().font_size(13.0))
                        .into_widget(),
                    FilledButton::new(
                        Some(Listener::new(move |app| {
                            finish_onboarding(app, &e_go);
                        })),
                        Some(
                            Row::new()
                                .spacing(8.0)
                                .children([
                                    Icon::new(Some(Icons::check())).size(18.0).into_widget(),
                                    Text::new("Accept Terms & Start Node").into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        )
    }

    fn build_lock_card(
        self: Handle<Self>,
        app: &App,
        _context: BuildContext,
        entity: &Entity<CyberflyAppState>,
    ) -> WidgetRef {
        let ctrl = app.get(self).unlock_ctrl.clone().expect("unlock ctrl");
        let e_unlock = entity.clone();

        section_card(
            "Unlock Cyberfly Wallet",
            Some("Enter your security PIN to access node controls, staking, and wallet transfers."),
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(12.0)
                .children([
                    TextField::new()
                        .controller(ctrl.erase())
                        .obscure_text(true)
                        .max_lines(Some(1))
                        .decoration(Some(
                            InputDecoration::new()
                                .label_text("Security PIN")
                                .border(OutlineInputBorder::new()),
                        ))
                        .into_widget(),
                    FilledButton::new(
                        Some(Listener::new(move |app| {
                            let pin = ctrl.text_value(app).trim().to_owned();
                            if unlock_with_pin(app, &e_unlock, &pin) {
                                ctrl.set_text(app, "");
                                self.set_state(app, |st| st.local_error = None);
                            } else {
                                self.set_state(app, |st| {
                                    st.local_error = Some("Incorrect PIN".to_owned());
                                });
                            }
                        })),
                        Some(
                            Row::new()
                                .spacing(8.0)
                                .children([
                                    Icon::new(Some(Icons::lock_open())).size(18.0).into_widget(),
                                    Text::new("Unlock").into_widget(),
                                ]),
                        ),
                    )
                    .into_widget(),
                ])
                .into_widget(),
        )
    }
}
