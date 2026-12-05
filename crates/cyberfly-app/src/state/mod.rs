use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use cyberfly_core::crypto::{hash_pin, public_key_hex, secret_to_signing_key, sign_message, verify_pin};
use cyberfly_core::kadena::{
    self, KadenaConfig, NodeRegistrationStatus, NodeStakeInfo, PollTxStatus, PreparedCommand,
    RewardInfo, StakeStats,
};
use cyberfly_core::models::{
    AppSettings, BackendMode, BlobRecord, ConnectionPathInfo, DbEntry, LogEntry, LogLevel,
    NodeInfo, NodeMetricsSnapshot, NodeStatus, PeerInfo, ThemePreference, WalletInfo,
};
use cyberfly_core::remote_client;
use cyberfly_core::wallet::{derive_wallet_from_mnemonic, generate_mnemonic};
use serde_json::Value;
use waft::{App, Entity, Timer};

use crate::platform::{
    HttpTransport, LocalNodeSlot, clear_node_logs, delete_persisted, embedded_p2p_supported,
    init_node_logging, load_persisted, read_node_logs, save_persisted,
};

const KEY_WALLET: &str = "wallet";
const KEY_SETTINGS: &str = "settings";
const KEY_PIN_HASH: &str = "pin_hash";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingStep {
    Welcome,
    CreateWallet,
    RestoreWallet,
    SetPin,
    TermsAndStart,
    Complete,
}

#[derive(Clone, Debug)]
pub struct CyberflyAppState {
    pub nav_index: usize,
    pub onboarding: OnboardingStep,
    pub pending_mnemonic: Option<String>,
    pub verify_indices: [usize; 3],
    pub wallet: Option<WalletInfo>,
    pub pin_hash: Option<String>,
    pub is_locked: bool,
    pub settings: AppSettings,

    pub local_node: LocalNodeSlot,
    pub node_info: NodeInfo,
    pub node_status: NodeStatus,
    pub peers: Vec<PeerInfo>,
    pub connection_paths: Vec<ConnectionPathInfo>,
    pub metrics: NodeMetricsSnapshot,
    pub node_action_busy: bool,
    pub startup_progress: String,
    pub show_inference: bool,
    pub inference_busy: bool,
    pub model_preparing: [bool; 2],
    pub shared_chat: bool,
    pub model_ready: [bool; 2],
    pub model_status: [String; 2],
    pub inference_result: String,
    pub last_speech_file: Option<String>,

    pub entries: Vec<DbEntry>,
    pub blobs: Vec<BlobRecord>,
    pub blob_preview: Option<(String, String)>,

    pub logs: Vec<LogEntry>,
    pub log_filter_level: Option<LogLevel>,
    pub log_search: String,

    pub kadena_config: KadenaConfig,
    pub kda_balance: Option<f64>,
    pub cfly_balance: Option<f64>,
    pub apy: Option<f64>,
    pub stake_stats: Option<StakeStats>,
    pub account_nodes: Vec<String>,
    pub my_node_reg: Option<NodeRegistrationStatus>,
    pub my_node_stake: Option<NodeStakeInfo>,
    pub my_node_reward: Option<RewardInfo>,
    pub active_nodes: Vec<Value>,
    pub selected_network_peer: Option<String>,
    pub kadena_loading: bool,

    pub pending_tx_key: Option<String>,
    pub pending_tx_label: Option<String>,
    pub pending_tx_status: Option<String>,

    pub last_error: Option<String>,
    pub last_notice: Option<String>,
}

impl CyberflyAppState {
    pub fn bootstrap() -> Self {
        init_node_logging();
        let wallet: Option<WalletInfo> = load_persisted(KEY_WALLET);
        let pin_hash: Option<String> = load_persisted(KEY_PIN_HASH);
        let mut settings: AppSettings = load_persisted(KEY_SETTINGS).unwrap_or_default();
        if !embedded_p2p_supported() && settings.backend_mode == BackendMode::Embedded {
            settings.backend_mode = BackendMode::Remote;
        }

        let is_onboarded = wallet.is_some() && pin_hash.is_some() && settings.terms_accepted;
        let onboarding = if is_onboarded {
            OnboardingStep::Complete
        } else {
            OnboardingStep::Welcome
        };

        Self {
            nav_index: 0,
            onboarding,
            pending_mnemonic: None,
            verify_indices: [0, 5, 11],
            wallet,
            pin_hash: pin_hash.clone(),
            is_locked: is_onboarded && pin_hash.is_some(),
            settings,
            local_node: LocalNodeSlot::default(),
            node_info: NodeInfo::default(),
            node_status: NodeStatus::stopped(),
            peers: Vec::new(),
            connection_paths: Vec::new(),
            metrics: NodeMetricsSnapshot::default(),
            node_action_busy: false,
            startup_progress: String::new(),
            entries: Vec::new(),
            blobs: Vec::new(),
            blob_preview: None,
            logs: read_node_logs(Some(250)),
            log_filter_level: None,
            log_search: String::new(),
            kadena_config: KadenaConfig::default(),
            kda_balance: None,
            cfly_balance: None,
            apy: None,
            stake_stats: None,
            account_nodes: Vec::new(),
            my_node_reg: None,
            my_node_stake: None,
            my_node_reward: None,
            active_nodes: Vec::new(),
            selected_network_peer: None,
            kadena_loading: false,
            pending_tx_key: None,
            pending_tx_label: None,
            pending_tx_status: None,
            last_error: None,
            show_inference: false,
            inference_busy: false,
            model_preparing: [false; 2],
            shared_chat: false,
            model_ready: [false; 2],
            model_status: Default::default(),
            inference_result: String::new(),
            last_speech_file: None,
            last_notice: None,
        }
    }

    pub fn active_peer_id(&self) -> Option<String> {
        if !self.node_info.node_id.is_empty() {
            return Some(self.node_info.node_id.clone());
        }
        self.node_status
            .node_id
            .clone()
            .or_else(|| self.account_nodes.first().cloned())
    }

    pub fn persist_settings(&self) {
        let _ = save_persisted(KEY_SETTINGS, &self.settings);
    }
}

pub fn init_app_entity(app: &mut App) -> Entity<CyberflyAppState> {
    let entity = app.new_entity(|_| CyberflyAppState::bootstrap());
    let should_auto_start = {
        let s = app.read(&entity);
        s.onboarding == OnboardingStep::Complete
            && s.settings.auto_start
            && s.settings.backend_mode == BackendMode::Embedded
            && embedded_p2p_supported()
    };

    if should_auto_start {
        start_node_action(app, entity.clone());
    }
    if app.read(&entity).wallet.is_some() {
        refresh_kadena_action(app, entity.clone());
    }

    let tick_entity = entity.clone();
    Timer::periodic(app, Duration::from_secs(3), move |app, _timer| {
        let (onboarded, locked, embedded, tx_pending) = {
            let s = app.read(&tick_entity);
            (
                s.onboarding == OnboardingStep::Complete,
                s.is_locked,
                s.settings.backend_mode == BackendMode::Embedded && embedded_p2p_supported(),
                s.pending_tx_key.is_some(),
            )
        };
        if !onboarded || locked {
            return;
        }
        if embedded {
            sync_embedded_snapshot(app, &tick_entity);
        }
        if tx_pending {
            poll_pending_tx_action(app, tick_entity.clone());
        }
    });

    entity
}

pub fn sync_embedded_snapshot(app: &mut App, state: &Entity<CyberflyAppState>) {
    let slot = app.read(state).local_node.clone();
    let snap = slot.snapshot();
    let data = slot.get_all_data().ok();
    let logs = read_node_logs(Some(250));

    app.update(state, |s, cx| {
        if let Some((info, status, peers, paths)) = snap {
            s.node_info = info;
            s.node_status = status;
            s.peers = peers;
            s.connection_paths = paths;
        } else if !s.node_action_busy {
            s.node_status = NodeStatus::stopped();
            s.node_info.is_running = false;
            s.connection_paths.clear();
        }
        if let Some(entries) = data {
            s.entries = entries;
        }
        s.logs = logs;
        cx.notify();
    });

    if slot.is_active() {
        refresh_blobs_action(app, state.clone());
    }
}

pub fn begin_create_wallet(app: &mut App, state: &Entity<CyberflyAppState>) {
    match generate_mnemonic() {
        Ok(phrase) => {
            app.update(state, |s, cx| {
                s.pending_mnemonic = Some(phrase);
                s.verify_indices = [1, 6, 10];
                s.onboarding = OnboardingStep::CreateWallet;
                s.last_error = None;
                cx.notify();
            });
        }
        Err(err) => {
            app.update(state, |s, cx| {
                s.last_error = Some(err.to_string());
                cx.notify();
            });
        }
    }
}

pub fn complete_wallet_phrase(app: &mut App, state: &Entity<CyberflyAppState>, phrase: &str) -> bool {
    match derive_wallet_from_mnemonic(phrase) {
        Ok(wallet) => {
            if let Err(err) = save_persisted(KEY_WALLET, &wallet) {
                app.update(state, |s, cx| {
                    s.last_error = Some(err.to_string());
                    cx.notify();
                });
                return false;
            }
            app.update(state, |s, cx| {
                s.wallet = Some(wallet);
                s.pending_mnemonic = None;
                s.onboarding = if s.pin_hash.is_some() {
                    OnboardingStep::TermsAndStart
                } else {
                    OnboardingStep::SetPin
                };
                s.last_error = None;
                cx.notify();
            });
            true
        }
        Err(err) => {
            app.update(state, |s, cx| {
                s.last_error = Some(err.to_string());
                cx.notify();
            });
            false
        }
    }
}

pub fn save_new_pin(app: &mut App, state: &Entity<CyberflyAppState>, pin: &str) -> Result<()> {
    let hash = hash_pin(pin)?;
    save_persisted(KEY_PIN_HASH, &hash)?;
    app.update(state, |s, cx| {
        s.pin_hash = Some(hash);
        s.is_locked = false;
        s.onboarding = OnboardingStep::TermsAndStart;
        s.last_error = None;
        cx.notify();
    });
    Ok(())
}

pub fn unlock_with_pin(app: &mut App, state: &Entity<CyberflyAppState>, pin: &str) -> bool {
    let valid = app
        .read(state)
        .pin_hash
        .as_deref()
        .map(|stored| verify_pin(pin, stored))
        .unwrap_or(false);
    if valid {
        app.update(state, |s, cx| {
            s.is_locked = false;
            s.last_error = None;
            cx.notify();
        });
    }
    valid
}

pub fn verify_wallet_pin(app: &App, state: &Entity<CyberflyAppState>, pin: &str) -> bool {
    app.read(state)
        .pin_hash
        .as_deref()
        .map(|stored| verify_pin(pin, stored))
        .unwrap_or(false)
}

pub fn finish_onboarding(app: &mut App, state: &Entity<CyberflyAppState>) {
    app.update(state, |s, cx| {
        s.settings.terms_accepted = true;
        s.settings.has_started_node_before = true;
        s.onboarding = OnboardingStep::Complete;
        s.persist_settings();
        cx.notify();
    });
    if app.read(state).settings.backend_mode == BackendMode::Embedded && embedded_p2p_supported() {
        start_node_action(app, state.clone());
    } else {
        refresh_remote_action(app, state.clone());
    }
    refresh_kadena_action(app, state.clone());
}

pub fn set_theme_preference(app: &mut App, state: &Entity<CyberflyAppState>, pref: ThemePreference) {
    app.update(state, |s, cx| {
        s.settings.theme = pref;
        s.persist_settings();
        cx.notify();
    });
}

pub fn reset_wallet_and_node(app: &mut App, state: Entity<CyberflyAppState>) {
    stop_node_action(app, state.clone());
    delete_persisted(KEY_WALLET);
    delete_persisted(KEY_PIN_HASH);
    delete_persisted(KEY_SETTINGS);
    clear_node_logs();
    app.update(&state, |s, cx| {
        *s = CyberflyAppState::bootstrap();
        s.last_notice = Some("Wallet and settings reset".to_owned());
        cx.notify();
    });
}

pub fn start_node_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let (slot, sk, mut peers, region, is_embedded) = {
        let s = app.read(&state);
        if s.node_action_busy || s.local_node.is_active() {
            return;
        }
        let mut combined = s.settings.bootstrap_peers.clone();
        combined.extend(s.settings.manual_peers.clone());
        (
            s.local_node.clone(),
            s.wallet.as_ref().map(|w| w.secret_key.clone()),
            combined,
            s.settings.region.clone(),
            s.settings.backend_mode == BackendMode::Embedded && embedded_p2p_supported(),
        )
    };
    peers.retain(|p| !p.trim().is_empty());

    if !is_embedded {
        refresh_remote_action(app, state);
        return;
    }

    app.update(&state, |s, cx| {
        s.node_action_busy = true;
        s.startup_progress = "Binding Iroh 1.6 endpoint & Gossip swarm...".to_owned();
        s.last_error = None;
        cx.notify();
    });

    let _ = app.spawn(async move |cx| {
        let res = slot.start_node(sk, peers, region).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                s.node_action_busy = false;
                match res {
                    Ok(()) => {
                        s.startup_progress = "Node online & connected".to_owned();
                        s.last_notice = Some("Cyberfly P2P node started".to_owned());
                    }
                    Err(err) => {
                        s.startup_progress = format!("Start failed: {err}");
                        s.last_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
            sync_embedded_snapshot(app, &state);
            refresh_kadena_action(app, state.clone());
        });
    });
}

pub fn stop_node_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let slot = app.read(&state).local_node.clone();
    if !slot.is_active() {
        return;
    }
    app.update(&state, |s, cx| {
        s.node_action_busy = true;
        s.last_error = None;
        cx.notify();
    });

    let _ = app.spawn(async move |cx| {
        let res = slot.stop_node().await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                s.node_action_busy = false;
                s.node_status = NodeStatus::stopped();
                s.node_info.is_running = false;
                s.connection_paths.clear();
                match res {
                    Ok(()) => s.last_notice = Some("Cyberfly node stopped".to_owned()),
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
        });
    });
}

pub fn refresh_remote_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let http = HttpTransport::capture(app);
    let url = remote_client::graphql_endpoint(&app.read(&state).settings.remote_node_url);
    let payload = remote_client::build_overview_query();
    let db_query = remote_client::build_query_db_request("default");

    let _ = app.spawn(async move |cx| {
        let overview = http.post_json(&url, payload).await;
        let data_res = http.post_json(&url, db_query).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match overview.and_then(|body| remote_client::parse_overview_response(&body)) {
                    Ok(snap) => {
                        s.node_info = snap.info;
                        s.node_status = snap.status;
                        s.peers = snap.peers;
                        s.metrics = snap.metrics;
                        s.last_error = None;
                    }
                    Err(err) => {
                        s.last_error = Some(format!("Remote GraphQL failed: {err}"));
                    }
                }
                if let Ok(body) = data_res
                    && let Ok(entries) = remote_client::parse_query_db_response("default", &body)
                {
                    s.entries = entries;
                }
                cx.notify();
            });
        });
    });
}

pub fn dial_peer_action(app: &mut App, state: Entity<CyberflyAppState>, target: String) {
    let trimmed = target.trim().to_owned();
    if trimmed.is_empty() {
        return;
    }
    let slot = app.read(&state).local_node.clone();
    let _ = app.spawn(async move |cx| {
        let res = slot.dial_peer(trimmed.clone()).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(dialed_id) => {
                        if !s.settings.manual_peers.contains(&trimmed) {
                            s.settings.manual_peers.push(trimmed);
                            s.persist_settings();
                        }
                        s.last_notice = Some(format!("Dialed & pinned peer {dialed_id}"));
                        s.last_error = None;
                    }
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
            sync_embedded_snapshot(app, &state);
        });
    });
}

pub fn add_blob_action(
    app: &mut App,
    state: Entity<CyberflyAppState>,
    content: String,
    label: Option<String>,
) {
    if content.trim().is_empty() {
        return;
    }
    let slot = app.read(&state).local_node.clone();
    let _ = app.spawn(async move |cx| {
        let res = slot.add_blob(content.into_bytes(), label).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(rec) => {
                        s.last_notice = Some(format!("Stored Iroh blob {}", &rec.hash[..12.min(rec.hash.len())]));
                        s.last_error = None;
                    }
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
            refresh_blobs_action(app, state);
        });
    });
}

pub fn download_blob_action(
    app: &mut App,
    state: Entity<CyberflyAppState>,
    ticket: String,
    label: Option<String>,
) {
    if ticket.trim().is_empty() {
        return;
    }
    let slot = app.read(&state).local_node.clone();
    let _ = app.spawn(async move |cx| {
        let res = slot.download_blob(ticket.trim().to_owned(), label).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(rec) => {
                        s.last_notice = Some(format!("Fetched blob ({} bytes)", rec.size_bytes));
                        s.last_error = None;
                    }
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
            refresh_blobs_action(app, state);
        });
    });
}

pub fn refresh_blobs_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let slot = app.read(&state).local_node.clone();
    if !slot.is_active() {
        return;
    }
    let _ = app.spawn(async move |cx| {
        let res = slot.list_blobs().await;
        cx.update(|app| {
            if let Ok(list) = res {
                app.update(&state, |s, cx| {
                    s.blobs = list;
                    cx.notify();
                });
            }
        });
    });
}

pub fn read_blob_action(app: &mut App, state: Entity<CyberflyAppState>, hash: String) {
    let slot = app.read(&state).local_node.clone();
    let _ = app.spawn(async move |cx| {
        let res = slot.read_blob(hash.clone()).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(bytes) => {
                        let text = String::from_utf8(bytes)
                            .unwrap_or_else(|e| format!("<binary {} bytes>", e.into_bytes().len()));
                        s.blob_preview = Some((hash, text));
                    }
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
        });
    });
}

pub fn store_data_action(
    app: &mut App,
    state: Entity<CyberflyAppState>,
    db_name: String,
    key: String,
    value: String,
) {
    let (wallet, slot, remote_url, is_embedded) = {
        let s = app.read(&state);
        (
            s.wallet.clone(),
            s.local_node.clone(),
            s.settings.remote_node_url.clone(),
            s.settings.backend_mode == BackendMode::Embedded && embedded_p2p_supported(),
        )
    };
    let Some(wallet) = wallet else {
        app.update(&state, |s, cx| {
            s.last_error = Some("No wallet loaded to sign operation".to_owned());
            cx.notify();
        });
        return;
    };
    let http = HttpTransport::capture(app);
    let clean_db = if db_name.trim().is_empty() {
        "default".to_owned()
    } else {
        db_name.trim().to_owned()
    };
    let clean_key = key.trim().to_owned();
    if clean_key.is_empty() {
        return;
    }

    let _ = app.spawn(async move |cx| {
        let res = if is_embedded {
            let sk_res: Result<String> = (|| {
                let sk_bytes: [u8; 32] = hex::decode(&wallet.secret_key)?
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("secret key must be 32 bytes"))?;
                let signing_key = secret_to_signing_key(&sk_bytes);
                let _pk = public_key_hex(&signing_key);
                let op_id = uuid::Uuid::new_v4().to_string();
                let ts = Utc::now().timestamp_millis();
                let payload = format!("{op_id}:{ts}:{clean_db}:{clean_key}:{value}");
                Ok(sign_message(&signing_key, payload.as_bytes()))
            })();
            match sk_res {
                Ok(sig) => {
                    slot.store_data(clean_db, clean_key, value.into_bytes(), wallet.public_key, sig)
                        .await
                }
                Err(e) => Err(e),
            }
        } else {
            let url = remote_client::graphql_endpoint(&remote_url);
            match remote_client::build_submit_data_request(&wallet, &clean_db, &clean_key, &value) {
                Ok(body) => http.post_json(&url, body).await.map(|_| ()),
                Err(e) => Err(e),
            }
        };

        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(()) => {
                        s.last_notice = Some("Signed data entry stored & broadcast".to_owned());
                        s.last_error = None;
                    }
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
            if is_embedded {
                sync_embedded_snapshot(app, &state);
            } else {
                refresh_remote_action(app, state);
            }
        });
    });
}

pub fn trigger_sync_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let slot = app.read(&state).local_node.clone();
    let _ = app.spawn(async move |cx| {
        let res = slot.request_sync(None).await;
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(()) => s.last_notice = Some("Network CRDT sync broadcast".to_owned()),
                    Err(err) => s.last_error = Some(err.to_string()),
                }
                cx.notify();
            });
            sync_embedded_snapshot(app, &state);
        });
    });
}

pub fn delete_entry_action(app: &mut App, state: &Entity<CyberflyAppState>, db_name: &str, key: &str) {
    let slot = app.read(state).local_node.clone();
    if let Err(err) = slot.delete_local_data(db_name, key) {
        app.update(state, |s, cx| {
            s.last_error = Some(err.to_string());
            cx.notify();
        });
    } else {
        sync_embedded_snapshot(app, state);
    }
}

pub fn refresh_kadena_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let (wallet, cfg, peer_id_hint) = {
        let s = app.read(&state);
        (
            s.wallet.clone(),
            s.kadena_config.clone(),
            s.active_peer_id(),
        )
    };
    let http = HttpTransport::capture(app);

    app.update(&state, |s, cx| {
        s.kadena_loading = true;
        cx.notify();
    });

    let _ = app.spawn(async move |cx| {
        let kda_bal = if let Some(ref w) = wallet {
            local_number(&http, kadena::build_get_kda_balance_cmd(&cfg, &w.account)).await
        } else {
            None
        };
        let cfly_bal = if let Some(ref w) = wallet {
            local_number(&http, kadena::build_get_cfly_balance_cmd(&cfg, &w.account)).await
        } else {
            None
        };
        let apy = local_number(&http, kadena::build_get_apy_cmd(&cfg)).await;
        let stake_stats = local_value(&http, kadena::build_get_stake_stats_cmd(&cfg))
            .await
            .and_then(|v| StakeStats::from_pact_value(&v).ok());

        let acct_nodes = if let Some(ref w) = wallet {
            local_value(&http, kadena::build_get_account_nodes_cmd(&cfg, &w.account))
                .await
                .and_then(|v| {
                    v.as_array().map(|arr| {
                        arr.iter()
                            .filter_map(|x| {
                                x.as_str()
                                    .map(ToOwned::to_owned)
                                    .or_else(|| {
                                        x.get("peer_id")
                                            .or_else(|| x.get("peerId"))
                                            .and_then(Value::as_str)
                                            .map(ToOwned::to_owned)
                                    })
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let target_peer = peer_id_hint.or_else(|| acct_nodes.first().cloned());
        let (reg, stake, reward) = if let Some(ref pid) = target_peer {
            let r = local_value(&http, kadena::build_get_node_info_cmd(&cfg, pid))
                .await
                .and_then(|v| NodeRegistrationStatus::from_pact_value(&v).ok());
            let st = local_value(&http, kadena::build_get_node_stake_cmd(&cfg, pid))
                .await
                .and_then(|v| NodeStakeInfo::from_pact_value(&v).ok());
            let rw = local_value(&http, kadena::build_calculate_rewards_cmd(&cfg, pid))
                .await
                .and_then(|v| RewardInfo::from_pact_value(&v).ok());
            (r, st, rw)
        } else {
            (None, None, None)
        };

        let all_active = local_value(&http, kadena::build_get_all_active_nodes_cmd(&cfg))
            .await
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();

        cx.update(|app| {
            app.update(&state, |s, cx| {
                s.kadena_loading = false;
                if let Some(v) = kda_bal {
                    s.kda_balance = Some(v);
                }
                if let Some(v) = cfly_bal {
                    s.cfly_balance = Some(v);
                }
                if let Some(v) = apy {
                    s.apy = Some(v);
                }
                if stake_stats.is_some() {
                    s.stake_stats = stake_stats;
                }
                s.account_nodes = acct_nodes;
                s.my_node_reg = reg;
                s.my_node_stake = stake;
                s.my_node_reward = reward;
                if !all_active.is_empty() {
                    s.active_nodes = all_active;
                }
                cx.notify();
            });
        });
    });
}

pub fn submit_kadena_tx(
    app: &mut App,
    state: Entity<CyberflyAppState>,
    label: String,
    cmd_res: Result<PreparedCommand>,
) {
    let cmd = match cmd_res {
        Ok(c) => c,
        Err(err) => {
            app.update(&state, |s, cx| {
                s.last_error = Some(err.to_string());
                cx.notify();
            });
            return;
        }
    };
    let http = HttpTransport::capture(app);
    app.update(&state, |s, cx| {
        s.pending_tx_label = Some(label.clone());
        s.pending_tx_status = Some("Submitting to Chainweb...".to_owned());
        s.last_error = None;
        cx.notify();
    });

    let _ = app.spawn(async move |cx| {
        let res = http
            .post_json(&cmd.url, cmd.body)
            .await
            .and_then(|body| kadena::extract_send_request_key(&body));
        cx.update(|app| {
            app.update(&state, |s, cx| {
                match res {
                    Ok(rk) => {
                        s.pending_tx_key = Some(rk.clone());
                        s.pending_tx_status = Some("Pending confirmation...".to_owned());
                        s.last_notice = Some(format!("{label} submitted ({rk})"));
                    }
                    Err(err) => {
                        s.pending_tx_status = Some(format!("Submit failed: {err}"));
                        s.last_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        });
    });
}

pub fn poll_pending_tx_action(app: &mut App, state: Entity<CyberflyAppState>) {
    let (rk_opt, cfg) = {
        let s = app.read(&state);
        (s.pending_tx_key.clone(), s.kadena_config.clone())
    };
    let Some(rk) = rk_opt else {
        return;
    };
    let http = HttpTransport::capture(app);
    let poll = kadena::build_poll_request(&cfg, &rk);

    let _ = app.spawn(async move |cx| {
        let status_res = http
            .post_json(&poll.url, poll.body)
            .await
            .and_then(|body| kadena::parse_poll_status(&body, &rk));

        cx.update(|app| {
            let mut should_refresh = false;
            app.update(&state, |s, cx| {
                if s.pending_tx_key.as_deref() != Some(&rk) {
                    return;
                }
                if let Ok(status) = status_res {
                    match status {
                        PollTxStatus::Pending => {
                            s.pending_tx_status = Some("Pending confirmation...".to_owned());
                        }
                        PollTxStatus::Confirmed => {
                            s.pending_tx_key = None;
                            s.pending_tx_status = Some("Confirmed on Chainweb".to_owned());
                            s.last_notice = Some("Chainweb transaction confirmed!".to_owned());
                            should_refresh = true;
                        }
                        PollTxStatus::Failed(msg) => {
                            s.pending_tx_key = None;
                            s.pending_tx_status = Some(format!("Failed: {msg}"));
                            s.last_error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
            if should_refresh {
                refresh_kadena_action(app, state);
            }
        });
    });
}

async fn local_value(http: &HttpTransport, cmd: Result<PreparedCommand>) -> Option<Value> {
    let cmd = cmd.ok()?;
    let body = http.post_json(&cmd.url, cmd.body).await.ok()?;
    kadena::extract_local_success_data(&body).ok()
}

async fn local_number(http: &HttpTransport, cmd: Result<PreparedCommand>) -> Option<f64> {
    let val = local_value(http, cmd).await?;
    kadena::parse_kadena_number(Some(&val))
}

pub fn format_countdown(seconds: i64) -> String {
    if seconds <= 0 {
        return "Claimable now".to_owned();
    }
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    format!("{h:02}h {m:02}m {s:02}s")
}

pub fn distinct_databases(entries: &[DbEntry]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for e in entries {
        set.insert(e.db_name.clone());
    }
    set.into_iter().collect()
}

pub fn clear_logs_action(app: &mut App, state: &Entity<CyberflyAppState>) {
    clear_node_logs();
    app.update(state, |s, cx| {
        s.logs.clear();
        cx.notify();
    });
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub fn run_local_inference(app: &mut App, state: Entity<CyberflyAppState>, text: String, embed: bool) {
    if app.read(&state).inference_busy { return; }
    let shared = !embed && app.read(&state).shared_chat;
    if text.trim().is_empty() || text.len() > 4096 {
        app.update(&state, |s, cx| { s.inference_result = "Enter 1–4096 bytes of text".into(); cx.notify(); });
        return;
    }
    app.update(&state, |s, cx| {
        s.inference_busy = true;
        s.inference_result = "Running inference…".into();
        cx.notify();
    });
    let _ = app.spawn(async move |cx| {
        if shared {
            if let Ok(reply) = crate::platform::shared_chat(Some(text.clone())).await {
                cx.update(|app| app.update(&state, |s, cx| {
                    s.inference_busy = false;
                    s.inference_result = reply;
                    cx.notify();
                }));
                return;
            }
            cx.update(|app| app.update(&state, |s, cx| {
                s.shared_chat = false;
                s.model_ready[0] = false;
                s.model_preparing[0] = true;
                s.model_status[0] = "Shared chat unavailable. Preparing Waft chat…".into();
                cx.notify();
            }));
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let progress = state.clone();
            cx.update(|app| { let _ = app.spawn(async move |cx| {
                while let Some(message) = rx.recv().await {
                    cx.update(|app| app.update(&progress, |s, cx| {
                        if s.model_preparing[0] { s.model_status[0] = message; cx.notify(); }
                    }));
                }
            }); });
            let ready = crate::platform::download_model(false, tx).await;
            let success = ready.is_ok();
            cx.update(|app| app.update(&state, |s, cx| {
                s.model_preparing[0] = false;
                s.model_ready[0] = success;
                s.model_status[0] = ready.unwrap_or_else(|e| format!("Download failed: {e:#}"));
                if !success { s.inference_busy = false; s.inference_result.clear(); }
                cx.notify();
            }));
            if !success { return; }
        }
        let result = crate::platform::local_inference(text, embed).await;
        cx.update(|app| app.update(&state, |s, cx| {
            s.inference_busy = false;
            s.inference_result = result.unwrap_or_else(|e| format!("Inference failed: {e:#}"));
            cx.notify();
        }));
    });
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub fn download_model(app: &mut App, state: Entity<CyberflyAppState>, embed: bool) {
    let index = usize::from(embed);
    if app.read(&state).model_preparing[index] { return; }
    app.update(&state, |s, cx| {
        s.model_preparing[index] = true;
        s.model_status[index] = "Checking model…".into();
        cx.notify();
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let progress_state = state.clone();
    let _ = app.spawn(async move |cx| {
        while let Some(message) = rx.recv().await {
            cx.update(|app| app.update(&progress_state, |s, cx| {
                if s.model_preparing[index] { s.model_status[index] = message; cx.notify(); }
            }));
        }
    });
    let _ = app.spawn(async move |cx| {
        let provider = if embed { None } else { crate::platform::shared_chat(None).await.ok() };
        let shared = provider.is_some();
        let result = match provider {
            Some(name) => Ok(format!("Ready · {name}")),
            None => crate::platform::download_model(embed, tx).await,
        };
        cx.update(|app| app.update(&state, |s, cx| {
            if !embed { s.shared_chat = shared; }
            s.model_preparing[index] = false;
            s.model_ready[index] = result.is_ok();
            s.model_status[index] = result.unwrap_or_else(|e| format!("Download failed: {e:#}"));
            cx.notify();
        }));
    });
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub fn run_desktop_media(app: &mut App, state: Entity<CyberflyAppState>, input: String, model: &'static str) {
    if app.read(&state).inference_busy { return; }
    if input.trim().is_empty() || input.len() > 4096 {
        app.update(&state, |s, cx| { s.inference_result = "Enter text for speech or an image path for OCR (up to 4096 bytes).".into(); cx.notify(); });
        return;
    }
    app.update(&state, |s, cx| { s.inference_busy = true; s.inference_result = format!("Preparing {model} for local inference…"); cx.notify(); });
    let _ = app.spawn(async move |cx| {
        let result = crate::platform::desktop_media(model, input).await;
        cx.update(|app| app.update(&state, |s, cx| {
            s.inference_busy = false;
            s.inference_result = match result {
                Ok(output) if model.starts_with("pp-ocr") => output,
                Ok(path) => { s.last_speech_file = Some(path.clone()); format!("WAV saved to {path}") },
                Err(error) => error.to_string(),
            };
            cx.notify();
        }));
    });
}
