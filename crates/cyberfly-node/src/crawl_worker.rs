//! Qefro Intel Distributed Crawl Mesh over Iroh Gossip for CyberFly Waft (Mobile & Desktop).
//!
//! Protocol-compatible 1-for-1 with `cyberfly-rust-node` and `intel.qefro.com`:
//! - Subscribes to `cyberfly-crawl-jobs-v1-00000000!` and `cyberfly-crawl-results-v1-00000!`.
//! - Whitelists ONLY Qefro Intel's Ed25519 coordinator public key (`DEFAULT_QEFRO_COORDINATOR_PUBKEY`,
//!   overrideable via `CYBERFLY_CRAWL_COORDINATOR_PUBKEYS`).
//! - Jittered free-node election over gossip (`TaskOffer` / `TaskClaim`) so busy devices skip and
//!   only ONE free node crawls each batch.
//! - Strict SSRF protection on both crawl targets and callback URLs.
//! - Mobile-friendly concurrency (4 on Android/iOS, 8 on Desktop) with zero `regex` bloat.
//! - Signs every result batch with the node's Ed25519 `SigningKey`, broadcasts onto
//!   `cyberfly-crawl-results-v1`, and posts directly to `task.callback_url`.

use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use chrono::Utc;
use cyberfly_core::{LogLevel, crypto};
use dashmap::DashMap;
use ed25519_dalek::SigningKey;
use futures::stream::{self, StreamExt};
use iroh_gossip::GossipSender;
use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, HeaderMap, HeaderValue, UPGRADE_INSECURE_REQUESTS, USER_AGENT,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::log_buffer::add_log_entry;

pub const CYBERFLY_CRAWL_JOBS_TOPIC_BYTES: [u8; 32] = *b"cyberfly-crawl-jobs-v1-00000000!";
pub const CYBERFLY_CRAWL_RESULTS_TOPIC_BYTES: [u8; 32] = *b"cyberfly-crawl-results-v1-00000!";

pub const DEFAULT_QEFRO_COORDINATOR_PUBKEY: &str =
    "7c54faeb1bc295730a4a38c598fbb6c6bf5352fe3f2403d389bc5851d077fe9a";

const MAX_TS_DRIFT_SECS: i64 = 300;

const MULTI_PART_TLDS: &[&str] = &[
    "co.uk", "org.uk", "com.au", "co.jp", "co.in", "com.br", "com.cn", "com.sg", "co.nz", "co.za",
    "com.mx", "com.tr", "com.ar", "co.id", "com.my", "com.ph", "com.vn", "co.kr", "com.ua",
    "com.pl", "com.es", "co.il", "com.ng", "com.pk",
];

const IGNORED_EMAIL_DOMAINS: &[&str] = &[
    "example.com",
    "test.com",
    "sentry.io",
    "wixpress.com",
    "w3.org",
    "schema.org",
    "googleusercontent.com",
    "gstatic.com",
    "googleapis.com",
];

const MAX_CRAWL_BODY_BYTES: usize = 200_000;
const MAX_SPA_JS_FILES: usize = 3;
const MAX_SPA_JS_BYTES: usize = 250_000;
const MAX_SPA_JS_TOTAL_BYTES: usize = 500_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrawlHostTarget {
    pub hostname: String,
    pub detections: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedCrawlTask {
    pub task_id: String,
    pub coordinator_pubkey: String,
    pub timestamp: i64,
    pub hosts: Vec<CrawlHostTarget>,
    #[serde(default)]
    pub callback_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CrawlJobGossip {
    TaskOffer {
        task: SignedCrawlTask,
        coordinator_signature: String,
    },
    TaskClaim {
        task_id: String,
        node_pubkey: String,
        timestamp: i64,
        signature: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpiredDomainRow {
    pub root_domain: String,
    pub tld: String,
    pub detections_2018: i64,
    pub dns_status: i64,
    pub ns_count: i64,
    pub rdap_status: i64,
    pub verdict: String,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveAuditRow {
    pub hostname: String,
    pub tech_2018: String,
    pub detections_2018: i64,
    pub status_code: i64,
    pub final_url: String,
    pub is_https: i64,
    pub ttfb_ms: i64,
    pub title: String,
    pub generator: String,
    pub detected_techs: String,
    pub emails: String,
    pub contact_links: String,
    pub issues: String,
    pub state: String,
    pub error: String,
    pub scanned_at: String,
    pub has_chat_widget: Option<String>,
    pub chat_kinds: Option<String>,
    pub chat_providers: Option<String>,
    pub widget_evidence: Option<String>,
    pub email_source: Option<String>,
    pub whatsapp_phone: Option<String>,
    pub ad_pixels: Option<String>,
    pub social_links: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maps_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geo_lat_lng: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_description: Option<String>,
    pub expired_check: Option<ExpiredDomainRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeCrawlResult {
    pub audit: LiveAuditRow,
    pub resolved_ips: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitTaskBody {
    pub task_id: String,
    pub node_pubkey: String,
    pub timestamp: i64,
    pub results: Vec<NodeCrawlResult>,
    pub signature: String,
}

#[derive(Debug, Default)]
pub struct CrawlStats {
    pub tasks_completed: AtomicU64,
    pub domains_verified: AtomicU64,
}

pub struct CrawlMeshWorker {
    signing_key: SigningKey,
    node_pubkey: String,
    active_tasks: AtomicUsize,
    max_concurrent_tasks: usize,
    host_concurrency: usize,
    claimed_tasks: DashMap<String, String>,
    jobs_sender: Arc<Mutex<Option<GossipSender>>>,
    results_sender: Arc<Mutex<Option<GossipSender>>>,
    http_client: reqwest::Client,
    stats: Arc<CrawlStats>,
}

struct ActiveGuard {
    worker: Arc<CrawlMeshWorker>,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.worker.active_tasks.fetch_sub(1, Ordering::SeqCst);
    }
}

impl CrawlMeshWorker {
    pub fn new(
        signing_key: SigningKey,
        jobs_sender: Arc<Mutex<Option<GossipSender>>>,
        results_sender: Arc<Mutex<Option<GossipSender>>>,
        stats: Arc<CrawlStats>,
    ) -> Arc<Self> {
        let node_pubkey = hex::encode(signing_key.verifying_key().to_bytes());
        let default_host_conc = if cfg!(any(target_os = "android", target_os = "ios")) {
            4
        } else {
            8
        };
        let host_concurrency = std::env::var("CYBERFLY_CRAWL_CONCURRENCY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(default_host_conc)
            .clamp(1, 16);
        let max_concurrent_tasks = std::env::var("CYBERFLY_CRAWL_MAX_TASKS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(2)
            .clamp(1, 2);

        Arc::new(Self {
            signing_key,
            node_pubkey,
            active_tasks: AtomicUsize::new(0),
            max_concurrent_tasks,
            host_concurrency,
            claimed_tasks: DashMap::new(),
            jobs_sender,
            results_sender,
            http_client: build_http_client(),
            stats,
        })
    }

    pub fn handle_job_gossip(self: &Arc<Self>, payload: &[u8]) {
        if !crawl_enabled() {
            return;
        }
        let Ok(msg) = serde_json::from_slice::<CrawlJobGossip>(payload) else {
            return;
        };
        if self.claimed_tasks.len() > 1000 {
            self.claimed_tasks.clear();
        }

        match msg {
            CrawlJobGossip::TaskClaim {
                task_id,
                node_pubkey,
                timestamp,
                signature,
            } => {
                if !verify_gossip_claim(&task_id, &node_pubkey, timestamp, &signature) {
                    return;
                }
                let pk = node_pubkey.trim().to_lowercase();
                self.claimed_tasks
                    .entry(task_id)
                    .and_modify(|existing| {
                        if pk < *existing {
                            *existing = pk.clone();
                        }
                    })
                    .or_insert(pk);
            }
            CrawlJobGossip::TaskOffer {
                task,
                coordinator_signature,
            } => {
                if verify_coordinator_task(&task, &coordinator_signature).is_err() {
                    return;
                }
                if self.active_tasks.load(Ordering::SeqCst) >= self.max_concurrent_tasks {
                    return;
                }
                if self.claimed_tasks.contains_key(&task.task_id) {
                    return;
                }

                let worker = Arc::clone(self);
                tokio::spawn(async move {
                    let delay = jitter_delay_ms(&task.task_id, &worker.node_pubkey);
                    tokio::time::sleep(Duration::from_millis(delay)).await;

                    if worker.claimed_tasks.contains_key(&task.task_id)
                        || worker.active_tasks.load(Ordering::SeqCst) >= worker.max_concurrent_tasks
                    {
                        return;
                    }

                    // Claim over iroh-gossip
                    worker
                        .claimed_tasks
                        .insert(task.task_id.clone(), worker.node_pubkey.clone());
                    let ts = Utc::now().timestamp_millis();
                    let claim_msg =
                        format!("gossip_claim|{}|{}|{ts}", task.task_id, worker.node_pubkey);
                    let claim_sig = crypto::sign_message(&worker.signing_key, claim_msg.as_bytes());
                    if let Ok(bytes) = serde_json::to_vec(&CrawlJobGossip::TaskClaim {
                        task_id: task.task_id.clone(),
                        node_pubkey: worker.node_pubkey.clone(),
                        timestamp: ts,
                        signature: claim_sig,
                    }) && let Some(sender) = worker.jobs_sender.lock().await.as_ref()
                    {
                        let _ = sender.broadcast(Bytes::from(bytes)).await;
                    }

                    // Deterministic tie-break window
                    tokio::time::sleep(Duration::from_millis(160)).await;
                    let won = worker
                        .claimed_tasks
                        .get(&task.task_id)
                        .map(|w| *w == worker.node_pubkey)
                        .unwrap_or(false);
                    if !won {
                        return;
                    }

                    // Reserve local concurrency slot
                    let reserved = loop {
                        let cur = worker.active_tasks.load(Ordering::SeqCst);
                        if cur >= worker.max_concurrent_tasks {
                            break false;
                        }
                        if worker
                            .active_tasks
                            .compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        {
                            break true;
                        }
                    };
                    if !reserved {
                        return;
                    }
                    let _guard = ActiveGuard {
                        worker: Arc::clone(&worker),
                    };

                    let task_id = task.task_id.clone();
                    let host_count = task.hosts.len();
                    let callback_url = task.callback_url.clone();
                    add_log_entry(
                        LogLevel::Info,
                        format!(
                            "Crawl mesh: claimed {task_id} ({host_count} hosts) over iroh-gossip"
                        ),
                    );

                    let submission = execute_signed_task(
                        &worker.http_client,
                        &worker.signing_key,
                        task,
                        worker.host_concurrency,
                    )
                    .await;
                    let verified_count = submission.results.len() as u64;

                    // 1. Broadcast signed crawl results onto `cyberfly-crawl-results-v1`
                    if let Ok(bytes) = serde_json::to_vec(&submission)
                        && let Some(sender) = worker.results_sender.lock().await.as_ref()
                    {
                        let _ = sender.broadcast(Bytes::from(bytes)).await;
                    }

                    // 2. Deliver directly to callback_url if present & passes SSRF guard
                    if let Some(cb) = callback_url
                        && is_safe_callback_url(&cb).await
                    {
                        let _ = worker
                            .http_client
                            .post(&cb)
                            .json(&submission)
                            .timeout(Duration::from_secs(20))
                            .send()
                            .await;
                    }

                    worker.stats.tasks_completed.fetch_add(1, Ordering::Relaxed);
                    worker
                        .stats
                        .domains_verified
                        .fetch_add(verified_count, Ordering::Relaxed);
                    add_log_entry(
                        LogLevel::Info,
                        format!(
                            "Crawl mesh: submitted {verified_count} verified domains for {task_id}"
                        ),
                    );
                });
            }
        }
    }
}

fn crawl_enabled() -> bool {
    std::env::var("CYBERFLY_CRAWL_ENABLED")
        .map(|v| !matches!(v.trim().to_lowercase().as_str(), "0" | "false" | "no" | "off"))
        .unwrap_or(true)
}

fn platform_tag() -> &'static str {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        "cyberfly-waft-mobile"
    } else {
        "cyberfly-waft-desktop"
    }
}

pub fn whitelisted_coordinator_pubkeys() -> HashSet<String> {
    let raw = std::env::var("CYBERFLY_CRAWL_COORDINATOR_PUBKEYS")
        .unwrap_or_else(|_| DEFAULT_QEFRO_COORDINATOR_PUBKEY.to_owned());
    raw.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect()
}

fn valid_timestamp(ts: i64) -> bool {
    let ts_secs = if ts > 10_000_000_000 { ts / 1000 } else { ts };
    let now = Utc::now().timestamp();
    (now - ts_secs).abs() <= MAX_TS_DRIFT_SECS
}

pub fn verify_coordinator_task(task: &SignedCrawlTask, signature_hex: &str) -> Result<(), String> {
    let whitelist = whitelisted_coordinator_pubkeys();
    let pk = task.coordinator_pubkey.trim().to_lowercase();
    if !whitelist.contains(&pk) {
        return Err("Coordinator Ed25519 pubkey is not whitelisted".into());
    }
    if task.hosts.is_empty() || task.hosts.len() > 50 {
        return Err("Task hosts count must be between 1 and 50".into());
    }
    if !valid_timestamp(task.timestamp) {
        return Err("Task timestamp outside +/-300s window".into());
    }
    let hosts_csv = task
        .hosts
        .iter()
        .map(|h| h.hostname.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let canonical = format!(
        "task|{}|{}|{}|{}",
        task.task_id, pk, task.timestamp, hosts_csv
    );
    match crypto::verify_signature(&pk, canonical.as_bytes(), signature_hex.trim()) {
        Ok(true) => Ok(()),
        _ => Err("Invalid coordinator Ed25519 signature".into()),
    }
}

fn verify_gossip_claim(task_id: &str, node_pubkey: &str, timestamp: i64, sig_hex: &str) -> bool {
    if !valid_timestamp(timestamp) {
        return false;
    }
    let pk = node_pubkey.trim().to_lowercase();
    let msg = format!("gossip_claim|{task_id}|{pk}|{timestamp}");
    crypto::verify_signature(&pk, msg.as_bytes(), sig_hex.trim()).unwrap_or(false)
}

fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn sha256_hex(input: &str) -> String {
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    hex::encode(h.finalize())
}

fn jitter_delay_ms(task_id: &str, node_pubkey: &str) -> u64 {
    let mut h = Sha256::new();
    h.update(task_id.as_bytes());
    h.update(b":");
    h.update(node_pubkey.as_bytes());
    let d = h.finalize();
    let n = u64::from_le_bytes(d[..8].try_into().unwrap_or([0u8; 8]));
    60 + (n % 640)
}

fn build_http_client() -> reqwest::Client {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
        ),
    );
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
    );
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));
    headers.insert(UPGRADE_INSECURE_REQUESTS, HeaderValue::from_static("1"));
    reqwest::Client::builder()
        .default_headers(headers)
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .unwrap_or_default()
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || a == 0
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(m) = v6.to_ipv4_mapped() {
                return is_private_ip(IpAddr::V4(m));
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
        }
    }
}

async fn is_safe_callback_url(raw_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "https" | "http") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_low = host.to_lowercase();
    if host_low == "localhost"
        || host_low.ends_with(".local")
        || host_low.ends_with(".internal")
        || host_low.parse::<IpAddr>().is_ok()
    {
        return false;
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    match tokio::time::timeout(
        Duration::from_secs(4),
        tokio::net::lookup_host((host_low.as_str(), port)),
    )
    .await
    {
        Ok(Ok(addrs)) => {
            let mut saw_any = false;
            for a in addrs {
                saw_any = true;
                if is_private_ip(a.ip()) {
                    return false;
                }
            }
            saw_any
        }
        _ => false,
    }
}

fn parse_root_and_tld(hostname: &str) -> Option<(String, String)> {
    let h = hostname
        .trim()
        .to_lowercase()
        .trim_start_matches("www.")
        .to_owned();
    let parts: Vec<&str> = h.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let last2 = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    if MULTI_PART_TLDS.contains(&last2.as_str()) && parts.len() >= 3 {
        Some((format!("{}.{last2}", parts[parts.len() - 3]), last2))
    } else {
        Some((last2, parts[parts.len() - 1].to_owned()))
    }
}

fn authoritative_rdap_url(tld: &str, domain: &str) -> Option<String> {
    match tld {
        "com" => Some(format!("https://rdap.verisign.com/com/v1/domain/{domain}")),
        "net" => Some(format!("https://rdap.verisign.com/net/v1/domain/{domain}")),
        "org" => Some(format!(
            "https://rdap.publicinterestregistry.org/rdap/domain/{domain}"
        )),
        "io" | "ai" | "info" => Some(format!(
            "https://rdap.identitydigital.services/rdap/domain/{domain}"
        )),
        "dev" | "app" => Some(format!(
            "https://pubapi.registry.google/rdap/domain/{domain}"
        )),
        "in" => Some(format!("https://rdap.nixiregistry.in/rdap/domain/{domain}")),
        "com.br" | "br" => Some(format!("https://rdap.registro.br/domain/{domain}")),
        _ => None,
    }
}

async fn doh_ns(client: &reqwest::Client, url: &str, domain: &str) -> Option<(i64, i64)> {
    let r = client
        .get(url)
        .query(&[("name", domain), ("type", "NS")])
        .header(ACCEPT, "application/dns-json")
        .timeout(Duration::from_secs(7))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v = r.json::<serde_json::Value>().await.ok()?;
    let st = v.get("Status").and_then(|x| x.as_i64())?;
    let ans = v
        .get("Answer")
        .and_then(|x| x.as_array())
        .map(|a| a.len() as i64)
        .unwrap_or(0);
    Some((st, ans))
}

async fn check_expired_safe(
    client: &reqwest::Client,
    host: &str,
    det: i64,
) -> Option<ExpiredDomainRow> {
    let (root, tld) = parse_root_and_tld(host)?;
    let rdap = authoritative_rdap_url(&tld, &root)?;
    let (cf_st, cf_ns) = doh_ns(client, "https://cloudflare-dns.com/dns-query", &root).await?;
    let mut rdap_status = -1;
    let verdict = if cf_st == 3 && cf_ns == 0 {
        match doh_ns(client, "https://dns.google/resolve", &root).await {
            Some((3, 0)) => match client.get(&rdap).timeout(Duration::from_secs(8)).send().await {
                Ok(rr) => {
                    rdap_status = rr.status().as_u16() as i64;
                    let body = rr.text().await.unwrap_or_default().to_lowercase();
                    let bad = body.contains("server not found")
                        || body.contains("not supported")
                        || body.contains("rate limit");
                    if rdap_status == 404 && !bad {
                        "AVAILABLE".to_owned()
                    } else if rdap_status == 200 {
                        "registered_no_ns".to_owned()
                    } else {
                        format!("nxdomain_rdap_{rdap_status}")
                    }
                }
                Err(_) => "nxdomain_rdap_err".to_owned(),
            },
            Some((0, n)) if n > 0 => "registered_active".to_owned(),
            _ => "dns_disagreement".to_owned(),
        }
    } else if cf_st == 0 && cf_ns > 0 {
        "registered_active".to_owned()
    } else {
        format!("dns_status_{cf_st}")
    };

    Some(ExpiredDomainRow {
        root_domain: root,
        tld,
        detections_2018: det,
        dns_status: cf_st,
        ns_count: cf_ns,
        rdap_status,
        verdict,
        checked_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    })
}

// ---------------------------------------------------------------------------
// Zero-regex lightweight HTML extractors (tiny mobile binary, UTF-8 safe)
// ---------------------------------------------------------------------------
fn extract_title(html: &str, low: &str) -> String {
    let Some(start_tag) = low.find("<title") else {
        return String::new();
    };
    let rest_low = &low[start_tag..];
    let Some(gt) = rest_low.find('>') else {
        return String::new();
    };
    let content_start = start_tag + gt + 1;
    let Some(end_rel) = low[content_start..].find("</title>") else {
        return String::new();
    };
    let raw = if html.is_char_boundary(content_start)
        && html.is_char_boundary(content_start + end_rel)
    {
        &html[content_start..content_start + end_rel]
    } else {
        &low[content_start..content_start + end_rel]
    };
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect()
}

fn extract_emails_light(low: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = low.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'@' {
            let mut l = i;
            while l > 0 && is_email_local(bytes[l - 1]) {
                l -= 1;
            }
            let mut r = i + 1;
            while r < len && is_email_domain(bytes[r]) {
                r += 1;
            }
            if l < i && r > i + 3 {
                let cand = low[l..r].trim_matches('.');
                if let Some((local, dom)) = cand.split_once('@')
                    && !local.is_empty()
                    && dom.contains('.')
                    && !dom.starts_with('.')
                    && !dom.ends_with('.')
                    && !IGNORED_EMAIL_DOMAINS.contains(&dom)
                    && !cand.ends_with(".png")
                    && !cand.ends_with(".jpg")
                    && !cand.ends_with(".jpeg")
                    && !cand.ends_with(".svg")
                    && !cand.ends_with(".webp")
                    && !cand.ends_with(".css")
                    && !cand.ends_with(".js")
                    && let Some(tld) = dom.rsplit('.').next()
                    && (2..=10).contains(&tld.len())
                    && tld.bytes().all(|b| b.is_ascii_alphabetic())
                {
                    out.insert(cand.to_owned());
                    if out.len() >= 5 {
                        break;
                    }
                }
            }
            i = r;
        } else {
            i += 1;
        }
    }
    out
}

fn is_email_local(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn extract_whatsapp_phone(low: &str) -> String {
    for needle in ["wa.me/", "whatsapp.com/send"] {
        let mut offset = 0;
        while let Some(pos) = low[offset..].find(needle) {
            let start = offset + pos + needle.len();
            let window = utf8_prefix(&low[start..], 64);
            let digits_source = if needle == "wa.me/" {
                window
            } else if let Some(p) = window.find("phone=") {
                &window[p + 6..]
            } else {
                ""
            };
            let trimmed = digits_source.trim_start_matches('+');
            let digits: String = trimmed
                .bytes()
                .take_while(|b| b.is_ascii_digit())
                .map(|b| b as char)
                .collect();
            if (8..=15).contains(&digits.len()) {
                return format!("+{digits}");
            }
            offset = start;
            if offset >= low.len() {
                break;
            }
        }
    }
    String::new()
}

fn extract_social_links(low: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for prefix in [
        "https://instagram.com/",
        "https://www.instagram.com/",
        "https://linkedin.com/company/",
        "https://www.linkedin.com/company/",
        "https://facebook.com/",
        "https://www.facebook.com/",
        "https://x.com/",
        "https://twitter.com/",
    ] {
        let mut offset = 0;
        while let Some(pos) = low[offset..].find(prefix) {
            let start = offset + pos;
            let rest = &low[start..];
            let end = rest
                .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\n' | '\r' | '\t' | '?' | '#'))
                .unwrap_or_else(|| rest.len().min(90));
            let url = rest[..end.min(90)].trim_end_matches('/');
            if url.len() > prefix.len() + 1 && seen.insert(url.to_owned()) {
                out.push(url.to_owned());
                if out.len() >= 4 {
                    return out;
                }
            }
            offset = start + prefix.len();
            if offset >= low.len() {
                break;
            }
        }
    }
    out
}

fn extract_meta_attr(html: &str, low: &str, attr_key: &str, attr_val: &str) -> String {
    let mut offset = 0;
    while let Some(pos) = low[offset..].find("<meta") {
        let start = offset + pos;
        let Some(gt_rel) = low[start..].find('>') else {
            break;
        };
        let tag_end = start + gt_rel + 1;
        let tag_low = &low[start..tag_end];
        let tag_orig = if html.is_char_boundary(start) && html.is_char_boundary(tag_end) {
            &html[start..tag_end]
        } else {
            tag_low
        };
        let key_match = get_html_attr(tag_orig, tag_low, attr_key)
            .map(|v| v.eq_ignore_ascii_case(attr_val))
            .unwrap_or(false);
        if key_match {
            if let Some(content) = get_html_attr(tag_orig, tag_low, "content") {
                if !content.trim().is_empty() {
                    return content;
                }
            }
        }
        offset = tag_end;
        if offset >= low.len() {
            break;
        }
    }
    String::new()
}

fn get_html_attr(tag_orig: &str, tag_low: &str, attr_name: &str) -> Option<String> {
    let pat = format!("{attr_name}=");
    let mut offset = 0;
    while let Some(pos) = tag_low[offset..].find(&pat) {
        let abs = offset + pos;
        if abs > 0 {
            let prev = tag_low.as_bytes()[abs - 1];
            if prev.is_ascii_alphanumeric() || prev == b'-' || prev == b'_' {
                offset = abs + pat.len();
                continue;
            }
        }
        let val_start = abs + pat.len();
        let rest_orig = &tag_orig[val_start..];
        let mut chars = rest_orig.chars();
        let first = chars.next()?;
        let val = if first == '"' || first == '\'' {
            let inner = &rest_orig[first.len_utf8()..];
            let end = inner.find(first)?;
            &inner[..end]
        } else {
            let end = rest_orig
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(rest_orig.len());
            &rest_orig[..end]
        };
        return Some(val.trim().to_owned());
    }
    None
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn extract_generator(html: &str, low: &str) -> String {
    decode_html_entities(&extract_meta_attr(html, low, "name", "generator"))
        .trim()
        .chars()
        .take(80)
        .collect()
}

/// Extract a clean meta description only when its length meets Google Search snippet
/// quality guidelines (non-trivial >= 50 chars, not keyword-stuffed <= 320 chars,
/// trimmed on a word boundary to <= 160 chars).
fn extract_meta_description(html: &str, low: &str) -> String {
    let sample_html = utf8_prefix(html, 80_000);
    let sample_low = utf8_prefix(low, 80_000);
    let mut raw = extract_meta_attr(sample_html, sample_low, "name", "description");
    if raw.is_empty() {
        raw = extract_meta_attr(sample_html, sample_low, "property", "og:description");
    }
    let cleaned = decode_html_entities(&raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let char_len = cleaned.chars().count();
    if !(50..=320).contains(&char_len) {
        return String::new();
    }
    if char_len <= 160 {
        return cleaned;
    }
    let truncated: String = cleaned.chars().take(160).collect();
    if let Some(pos) = truncated.rfind(' ')
        && pos >= 80
    {
        return format!("{}…", truncated[..pos].trim_end_matches([',', ';', '.']));
    }
    format!("{}…", truncated.trim_end())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BusinessLocation {
    pub address: String,
    pub city: String,
    pub country: String,
    pub maps_url: String,
    pub geo_lat_lng: String,
}

fn json_str(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.trim().to_owned(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Object(map)) => map
            .get("name")
            .and_then(|x| x.as_str())
            .map(|s| s.trim().to_owned())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn walk_jsonld_location(val: &serde_json::Value, out: &mut BusinessLocation, depth: usize) {
    if depth > 6 {
        return;
    }
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr {
                walk_jsonld_location(item, out, depth + 1);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(addr) = map.get("address") {
                if let Some(obj) = addr.as_object() {
                    if out.address.is_empty() {
                        let street = json_str(obj.get("streetAddress"));
                        let city = json_str(obj.get("addressLocality"));
                        let region = json_str(obj.get("addressRegion"));
                        let postal = json_str(obj.get("postalCode"));
                        let country = json_str(obj.get("addressCountry"));
                        let parts: Vec<String> = [
                            street.as_str(),
                            city.as_str(),
                            region.as_str(),
                            postal.as_str(),
                            country.as_str(),
                        ]
                        .iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| (*s).to_owned())
                        .collect();
                        if !parts.is_empty() {
                            out.address = parts.join(", ");
                        }
                        if out.city.is_empty() && !city.is_empty() {
                            out.city = city;
                        }
                        if out.country.is_empty() && !country.is_empty() {
                            out.country = if country.len() == 2 {
                                country.to_uppercase()
                            } else {
                                country
                            };
                        }
                    }
                } else if let Some(s) = addr.as_str()
                    && out.address.is_empty()
                    && !s.trim().is_empty()
                {
                    out.address = s.trim().to_owned();
                }
            }
            if let Some(geo) = map.get("geo").and_then(|g| g.as_object())
                && out.geo_lat_lng.is_empty()
            {
                let lat = json_str(geo.get("latitude"));
                let lng = json_str(geo.get("longitude"));
                if !lat.is_empty() && !lng.is_empty() {
                    out.geo_lat_lng = format!("{lat},{lng}");
                }
            }
            if out.maps_url.is_empty()
                && let Some(has_map) = map.get("hasMap").and_then(|v| v.as_str())
            {
                let trimmed = has_map.trim();
                if trimmed.starts_with("https://") && trimmed.contains("map") {
                    out.maps_url = trimmed.chars().take(280).collect();
                }
            }
            for k in [
                "@graph",
                "location",
                "mainEntity",
                "subOrganization",
                "department",
            ] {
                if let Some(sub) = map.get(k) {
                    walk_jsonld_location(sub, out, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn extract_maps_url_light(html: &str, low: &str) -> String {
    for needle in [
        "google.com/maps",
        "maps.google.",
        "maps.app.goo.gl/",
        "goo.gl/maps/",
    ] {
        let mut offset = 0;
        while let Some(pos) = low[offset..].find(needle) {
            let abs = offset + pos;
            let prefix = &low[..abs];
            if let Some(scheme_rel) = prefix.rfind("https://").or_else(|| prefix.rfind("http://")) {
                if abs - scheme_rel <= 24 {
                    let rest = &html[scheme_rel..];
                    let end = rest
                        .find(|c: char| {
                            c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')')
                        })
                        .unwrap_or(rest.len());
                    let url = rest[..end].trim_end_matches([',', ';', '.']);
                    if url.len() > needle.len() + 8 {
                        return url.chars().take(280).collect();
                    }
                }
            }
            offset = abs + needle.len();
            if offset >= low.len() {
                break;
            }
        }
    }
    String::new()
}

fn extract_coords_from_maps_url(url: &str) -> String {
    let Some(at_pos) = url.find('@') else {
        return String::new();
    };
    let rest = &url[at_pos + 1..];
    let mut parts = rest.split(',');
    let (Some(lat), Some(lng)) = (parts.next(), parts.next()) else {
        return String::new();
    };
    let valid_num = |s: &str| {
        let trimmed = s.strip_prefix('-').unwrap_or(s);
        let mut dot = trimmed.split('.');
        match (dot.next(), dot.next(), dot.next()) {
            (Some(a), Some(b), None) => {
                (1..=3).contains(&a.len())
                    && !b.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && b.bytes().all(|c| c.is_ascii_digit())
            }
            _ => false,
        }
    };
    if valid_num(lat) && valid_num(lng) {
        format!("{lat},{lng}")
    } else {
        String::new()
    }
}

pub fn extract_business_location(html: &str, low: &str) -> BusinessLocation {
    let mut out = BusinessLocation::default();
    let sample_html = utf8_prefix(html, 250_000);
    let sample_low = utf8_prefix(low, 250_000);

    let mut offset = 0;
    let mut parsed_blocks = 0usize;
    while parsed_blocks < 8 {
        let Some(rel) = sample_low[offset..].find("<script") else {
            break;
        };
        let start = offset + rel;
        let Some(gt_rel) = sample_low[start..].find('>') else {
            break;
        };
        let tag_end = start + gt_rel + 1;
        let Some(close_rel) = sample_low[tag_end..].find("</script>") else {
            break;
        };
        let close_pos = tag_end + close_rel;
        if sample_low[start..tag_end].contains("ld+json") {
            parsed_blocks += 1;
            let raw = sample_html[tag_end..close_pos].trim();
            if !raw.is_empty()
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(raw)
            {
                walk_jsonld_location(&val, &mut out, 0);
            }
            if !out.address.is_empty() && !out.geo_lat_lng.is_empty() && !out.maps_url.is_empty() {
                break;
            }
        }
        offset = close_pos + "</script>".len();
        if offset >= sample_low.len() {
            break;
        }
    }

    if out.maps_url.is_empty() {
        out.maps_url = extract_maps_url_light(sample_html, sample_low);
    }
    if out.geo_lat_lng.is_empty() && !out.maps_url.is_empty() {
        out.geo_lat_lng = extract_coords_from_maps_url(&out.maps_url);
    }
    out
}

fn any_contains(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

fn append_bytes_capped(buf: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) -> bool {
    let remaining = max_bytes.saturating_sub(buf.len());
    if remaining == 0 {
        return true;
    }
    let take = chunk.len().min(remaining);
    buf.extend_from_slice(&chunk[..take]);
    buf.len() >= max_bytes
}

async fn read_body_capped(mut resp: reqwest::Response, max_bytes: usize) -> String {
    let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
    while let Ok(Some(chunk)) = resp.chunk().await {
        if append_bytes_capped(&mut buf, &chunk, max_bytes) {
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn apply_implied_techs(detected: &mut Vec<String>) {
    const IMPLIES: &[(&str, &str)] = &[
        ("woocommerce", "wordpress"),
        ("wordfence", "wordpress"),
        ("nextjs", "react"),
        ("gatsby", "react"),
        ("remix", "react"),
        ("nuxtjs", "vue"),
        ("livewire", "laravel"),
        ("shopify-inbox", "shopify"),
    ];
    let mut implied_additions: Vec<String> = Vec::new();
    for (child, parent) in IMPLIES {
        if detected.iter().any(|t| t == child)
            && !detected.iter().any(|t| t == parent)
            && !implied_additions.iter().any(|t| t == parent)
        {
            implied_additions.push((*parent).to_owned());
        }
    }
    detected.extend(implied_additions);
}

const TECH_RULES: &[(&str, &[&str])] = &[
    // E-Commerce & Payments
    ("shopify", &["cdn.shopify.com", "sdks.shopifycdn.com", "shopify-checkout-api-token", "x-shopid", "x-shopify-stage", "shopify.theme", "myshopify.com"]),
    ("woocommerce", &["woocommerce", "/wp-content/plugins/woocommerce"]),
    ("magento", &["mage.cookies", "x-magento-", "magento"]),
    ("prestashop", &["prestashop", "/modules/ps_"]),
    ("opencart", &["catalog/view/theme", "route=common/home", "opencart", "ocsessid"]),
    ("bigcommerce", &["bigcommerce.com", "bigcommerce"]),
    ("ecwid", &["app.ecwid.com/script.js", "app.multiscreenstore.com/script.js"]),
    ("shoplazza", &["shoplazza_source"]),
    ("shopware", &["shopware", "sw-csrf-token", "/bundles/storefront/"]),
    ("vtex", &["server: vtex io", "vtexfingerprint", "vtexstoreversion", "vtex_session"]),
    ("salesforce-commerce-cloud", &["demandware ecommerce server", "/demandware.static/", "dw.ac"]),
    ("shift4shop", &["x-powered-by: 3dcart", "3d_upsell.js"]),
    ("nopcommerce", &["content=\"nopcommerce", "content='nopcommerce", "powered by nopcommerce"]),
    ("stripe", &["js.stripe.com/v3", "checkout.stripe.com"]),
    ("razorpay", &["checkout.razorpay.com/v1/checkout.js"]),
    ("paypal", &["paypal.com/sdk/js", "paypalobjects.com"]),
    ("paddle", &["cdn.paddle.com/paddle/"]),
    ("lemonsqueezy", &["assets.lemonsqueezy.com/lemon.js"]),
    ("chargebee", &["js.chargebee.com/v"]),
    ("recurly", &["js.recurly.com", "data-recurly"]),
    ("square", &["js.squareup.com"]),
    ("braintree", &["js.braintreegateway.com"]),
    ("klarna", &["x.klarnacdn.net", "klarna-placement"]),
    ("afterpay", &["portal.afterpay.com", "static.afterpay.com", "present-afterpay.js"]),
    ("affirm", &["affirm.com/js/"]),
    ("mollie", &["js.mollie.com/v", "mollie-payments-for-woocommerce"]),
    ("mercadopago", &["sdk.mercadopago.com"]),
    ("adyen", &["adyen.com"]),
    // Modern Frontend, Meta-Frameworks & Libraries
    ("nextjs", &["__next_data__", "/_next/static/", "self.__next_f.push", "x-nextjs-cache", "x-powered-by: next.js"]),
    ("nuxtjs", &["__nuxt__", "/_nuxt/", "x-powered-by: nuxt"]),
    ("astro", &["astro-island", "data-astro-cid-", "content=\"astro", "content='astro"]),
    ("sveltekit", &["__sveltekit_", "/_app/immutable/", "content=\"sveltekit", "content='sveltekit"]),
    ("remix", &["__remixcontext", "__remixmanifest"]),
    ("gatsby", &["___gatsby", "content=\"gatsby", "content='gatsby"]),
    ("vite", &["/@vite/client", "__vite_plugin_react_preamble_installed__"]),
    ("react", &["data-reactroot", "__react_devtools_global_hook__", "react-dom"]),
    ("vue", &["data-v-", "__vue__"]),
    ("angular", &["ng-version=", "_ngcontent-"]),
    ("alpinejs", &["alpine.min.js", "alpine.js"]),
    ("htmx", &["htmx.org", "hx-get=", "hx-post="]),
    ("livewire", &["livewire.min.js", "livewire.js", "wire:model", "wire:click", "wire:submit"]),
    ("inertiajs", &["x-inertia:", "&quot;component&quot;"]),
    ("blazor", &["blazor.server.js", "blazor.webassembly.js", "blazor.host.min.js"]),
    ("jquery", &["jquery.min.js", "jquery-"]),
    ("gsap", &["gsap.min.js", "gsap.js", "cdnjs.cloudflare.com/ajax/libs/gsap"]),
    ("threejs", &["three.min.js", "three.module.min.js", "three.js"]),
    ("chartjs", &["chart.umd.min.js", "chart.min.js"]),
    ("echarts", &["echarts.min.js", "echarts.js"]),
    ("bootstrap", &["bootstrap.min.js", "bootstrap.min.css", "bootstrap.js", "bootstrap.css"]),
    ("tailwindcss", &["--tw-border-spacing", "--tw-translate", "--tw-ring", "--tw-shadow", "tailwindcss", "@tailwindcss/browser"]),
    // Backend Frameworks
    ("rails", &["csrf-param", "authenticity_token"]),
    ("laravel", &["laravel_session", "xsrf-token"]),
    ("django", &["csrfmiddlewaretoken", "__admin_media_prefix__"]),
    ("hono", &["x-powered-by: hono"]),
    // CMS, Headless CMS, Docs & Site Builders
    ("wordpress", &["/wp-content/", "/wp-includes/", "content=\"wordpress", "content='wordpress", "x-redirect-by: wordpress", "api.w.org/"]),
    ("drupal", &["drupal.settings", "/sites/default/files", "x-generator: drupal"]),
    ("joomla", &["content=\"joomla", "content='joomla", "/media/jui/", "/media/system/js/"]),
    ("webflow", &["website-files.com", "data-wf-site", "content=\"webflow", "w-webflow-badge"]),
    ("framer", &["framerusercontent.com", "data-framer-appear-id", "content=\"framer"]),
    ("ghost", &["content=\"ghost", "ghost-sdk", "data-ghost-", "x-ghost-cache-status"]),
    ("strapi", &["x-powered-by: strapi", "strapi_jwt"]),
    ("sanity", &["cdn.sanity.io", "x-sanity-shard:"]),
    ("contentful", &["x-contentful-request-id:", "server: contentful", "images.ctfassets.net"]),
    ("directus", &["x-powered-by: directus"]),
    ("payload-cms", &["payloadcms.com", "payload-theme"]),
    ("prismic", &[".prismic.io/"]),
    ("storyblok", &["app.storyblok.com", "a.storyblok.com"]),
    ("datocms", &[".datocms-assets.com"]),
    ("statamic", &["x-powered-by: statamic", "statamic.cp"]),
    ("craft-cms", &["x-powered-by: craft cms", "craft_csrf_token", "craftsessionid"]),
    ("umbraco", &["x-umbraco-version:", "content=\"umbraco", "/umbraco/api"]),
    ("sitecore", &["edge.sitecorecloud.io", "sc_analytics_global_cookie"]),
    ("aem", &["/etc.clientlibs/", "/etc/clientlibs/", "aem-grid"]),
    ("docusaurus", &["content=\"docusaurus", "docusaurus_locale"]),
    ("gitbook", &["content=\"gitbook"]),
    ("mkdocs", &["content=\"mkdocs-"]),
    ("vitepress", &["content=\"vitepress"]),
    ("wix", &["static.wixstatic.com", "x-wix-request-id", "parastorage.com"]),
    ("squarespace", &["static1.squarespace.com", "squarespace-cdn.com", "server: squarespace"]),
    ("hubspot", &["js.hs-scripts.com", "hsforms.net", "x-hs-content-id", "x-hs-hub-id"]),
    // Cloud, Edge, Hosting & Security / WAF
    ("cloudflare", &["server: cloudflare", "cf-ray:", "cf-cache-status:", "challenges.cloudflare.com"]),
    ("vercel", &["x-vercel-id:", "x-vercel-cache:", "server: vercel"]),
    ("netlify", &["x-nf-request-id:", "server: netlify"]),
    ("railway", &["server: railway", "x-railway-edge:", "x-railway-request-id:"]),
    ("render", &["x-render-origin-server: render"]),
    ("flyio", &["fly-request-id:", "server: fly/"]),
    ("bunny", &["server: bunnycdn"]),
    ("heroku", &["vegur"]),
    ("azure", &["azure-regionname", "azure-sitename", "azure-slotname", "x-ms-gateway-requestid:", "arraffinity"]),
    ("fastly", &["x-served-by: cache-", "fastly-io", "fastly-debug-digest"]),
    ("akamai", &["x-akamai-transformed:", "x-edgeconnect-midmile-rtt:", "server: akamai"]),
    ("aws-cloudfront", &["x-amz-cf-id:", "x-amz-cf-pop:", "cloudfront"]),
    ("aws-s3", &["server: amazons3"]),
    ("github-pages", &["server: github.com", "x-github-request-id:"]),
    ("deno-deploy", &["server: deno"]),
    ("imperva", &["x-cdn: incapsula", "x-cdn: imperva", "x-iinfo:", "/_incapsula_resource"]),
    ("datadome", &["server: datadome", "x-datadome:", "ct.datadome.co/"]),
    ("perimeterx", &["client.a.pxi.pub/", "_pxhd", "_px3"]),
    ("sucuri", &["x-sucuri-id:", "x-sucuri-cache:", "server: sucuri"]),
    ("wordfence", &["/wp-content/plugins/wordfence/"]),
    ("nginx", &["server: nginx"]),
    ("openresty", &["server: openresty"]),
    ("caddy", &["server: caddy"]),
    ("varnish", &["x-varnish:", "varnish"]),
    ("litespeed", &["server: litespeed", "x-litespeed-cache"]),
    ("apache", &["server: apache"]),
    ("iis", &["server: microsoft-iis"]),
    ("tomcat", &["apache tomcat"]),
    ("jetty", &["server: jetty", "powered by jetty://"]),
    // Analytics, Marketing, Consent, Auth, Search & Forms
    ("ga4", &["googletagmanager.com/gtag/js"]),
    ("legacy-ua", &["google-analytics.com/analytics.js"]),
    ("gtm", &["googletagmanager.com/gtm.js?id=gtm-"]),
    ("posthog", &["posthog.init", "us.i.posthog.com", "eu.i.posthog.com", "app.posthog.com"]),
    ("amplitude", &["amplitude.com", "amplitude-plugins"]),
    ("datadog", &["datadoghq-browser-agent.com"]),
    ("new-relic", &["js-agent.newrelic.com", "nreum"]),
    ("rollbar", &["cdn.rollbar.com", "rollbar.js/"]),
    ("logrocket", &["cdn.lr-ingest.", "cdn.logrocket."]),
    ("fullstory", &[".fullstory.com/"]),
    ("heap", &["cdn.heapanalytics.com"]),
    ("fathom", &["cdn.usefathom.com/"]),
    ("umami", &["umami.js", "/umami/script.js"]),
    ("clarity", &["clarity.ms/tag/"]),
    ("hotjar", &["static.hotjar.com/c/hotjar-"]),
    ("plausible", &["plausible.io/js/script", "plausible.io/js/plausible"]),
    ("mixpanel", &["cdn.mxpnl.com", "mixpanel.init"]),
    ("segment", &["cdn.segment.com/analytics.js"]),
    ("launchdarkly", &["launchdarkly.com/", "launchdarkly-sdk."]),
    ("statsig", &["x-statsig-region:", "statsigapi.net"]),
    ("optimizely", &["optimizelyenduserid", "cdn.optimizely.com"]),
    ("vwo", &["dev.visualwebsiteoptimizer.com/"]),
    ("abtasty", &["try.abtasty.com"]),
    ("algolia", &["algoliasearch", ".algolia.net"]),
    ("meilisearch", &[".meilisearch.com"]),
    ("typesense", &["typesense.min.js", "typesense-api"]),
    ("typeform", &["embed.typeform.com/"]),
    ("tally", &["tally.so/widgets/embed.js"]),
    ("jotform", &[".jotform.com/"]),
    ("calendly", &["assets.calendly.com/"]),
    ("klaviyo", &["klaviyo.com"]),
    ("convertkit", &[".convertkit.com"]),
    ("activecampaign", &[".activehosted.com", ".app-us1.com", "activecampaign-subscription-forms"]),
    ("customerio", &["assets.customer.io"]),
    ("braze", &["js.appboycdn.com/web-sdk/"]),
    ("onesignal", &["cdn.onesignal.com"]),
    ("cookieyes", &["cookieyes.com/client_data/"]),
    ("onetrust", &["cdn.cookielaw.org", "otsdkstub.js", "optanonconsent"]),
    ("cookiebot", &["consent.cookiebot.com"]),
    ("osano", &["cmp.osano.com/"]),
    ("termly", &["app.termly.io/embed.min.js"]),
    ("sentry", &[".sentry-cdn.com/", "sentry-trace:"]),
    ("auth0", &["x-auth0-requestid:", "auth0.min.js"]),
    ("firebase", &["firebase.min.js", "firebasejs/", "__firebase_defaults__"]),
    ("clerk", &["npm/@clerk", "__clerk_db_jwt"]),
    ("supabase", &["@supabase/supabase-js", "cdn.supabase.com", ".supabase.co/auth/v1", ".supabase.co/rest/v1"]),
    ("turnstile", &["challenges.cloudflare.com/turnstile"]),
    ("hcaptcha", &["hcaptcha.com/1/api.js"]),
    ("recaptcha", &["google.com/recaptcha/api.js", "gstatic.com/recaptcha/"]),
    // DevOps, CI/CD, Observability & Enterprise Self-Hosted
    ("grafana", &["grafana_icon.svg", "grafana-app", "window.grafanabootdata"]),
    ("kibana", &["<title>kibana"]),
    ("uptime-kuma", &["uptime-kuma", "uptime kuma"]),
    ("zabbix", &["zabbix sia", "images/general/zabbix.ico"]),
    ("jenkins", &["x-jenkins:", "x-jenkins-session:", "jenkins-agent-"]),
    ("gitlab", &["navbar-gitlab", "about.gitlab.com/"]),
    ("harbor", &["<title>harbor</title>"]),
    ("argocd", &["<title>argo cd</title>"]),
    ("portainer", &["ng-app=\"portainer\"", "ng-app='portainer'"]),
    ("sonarqube", &["content=\"sonarqube"]),
    ("keycloak", &["log in to keycloak", "sign in to keycloak"]),
    ("jira", &["ams-build-number", "com.atlassian.jira", "jira.webresources"]),
    ("confluence", &["x-confluence-request-time:", "com-atlassian-confluence"]),
    ("metabase", &["_metabasebootstrap", "_metabaselocalization"]),
    ("superset", &["<title>superset</title>", "superset-logo-"]),
    ("airflow", &["/static/pin_100.png"]),
    ("discourse", &["content=\"discourse", "data-discourse-setup"]),
    ("mediawiki", &["powered by mediawiki", "content=\"mediawiki"]),
    ("phpmyadmin", &["pma_password", "phpmyadmin.css.php", "set-cookie: phpmyadmin="]),
    ("adminer", &["www.adminer.org/"]),
    ("rabbitmq", &["rabbitmq management"]),
    ("consul", &["consul by hashicorp"]),
];

const CHAT_RULES: &[(&str, &str, &[&str])] = &[
    ("tawk.to", "live_chat", &["embed.tawk.to"]),
    ("zendesk", "live_chat", &["static.zdassets.com", "v2.zopim.com"]),
    ("freshchat", "live_chat", &["wchat.freshchat.com", "fw-cdn.com"]),
    ("intercom", "live_chat", &["widget.intercom.io", "js.intercomcdn.com"]),
    ("crisp", "live_chat", &["client.crisp.chat"]),
    ("tidio", "live_chat", &["code.tidio.co"]),
    ("drift", "live_chat", &["js.driftt.com"]),
    ("ada", "live_chat", &["static.ada.support"]),
    ("gorgias", "live_chat", &["config.gorgias.chat", "gorgias-chat-bundle"]),
    ("livechat", "live_chat", &["cdn.livechatinc.com/tracking.js"]),
    ("helpscout", "live_chat", &["beacon-v2.helpscout.net"]),
    ("front-chat", "live_chat", &["chat-assets.frontapp.com"]),
    ("kustomer", "live_chat", &["cdn.kustomerapp.com"]),
    ("gladly", "live_chat", &["cdn.gladly.com"]),
    ("olark", "live_chat", &[".olark.com/"]),
    ("smartsupp", "live_chat", &[".smartsuppchat.com"]),
    ("liveperson", "live_chat", &["lptag.liveperson.net"]),
    ("shopify-inbox", "live_chat", &["shopify-chat-app", "shopifycloud.com/shopify-chat"]),
    ("hubspot-chat", "live_chat", &["js.hs-scripts.com", "hubspot-messages-iframe"]),
    ("floating-whatsapp", "whatsapp_widget", &["whatsapp-chat-button", "joinchat", "wa-widget", "elfsight"]),
    ("wa.me", "whatsapp_link", &["wa.me/", "api.whatsapp.com/send"]),
];

const AD_RULES: &[(&str, &[&str])] = &[
    ("meta-pixel", &["connect.facebook.net", "fbevents.js"]),
    ("google-ads", &["googleadservices.com/pagead/conversion"]),
    ("tiktok-pixel", &["analytics.tiktok.com/i18n/pixel"]),
    ("pinterest-tag", &["s.pinimg.com/ct/core.js"]),
    ("linkedin-insight", &["snap.licdn.com/li.lms-analytics/insight.min.js"]),
];

const JS_OVERRIDE_RULES: &[(&str, &[&str])] = &[
    ("shopify", &["cdn.shopify.com", "sdks.shopifycdn.com", "shopify-checkout-api-token", "shopify.theme", "myshopify.com"]),
    ("woocommerce", &["/wp-content/plugins/woocommerce", "wc_add_to_cart_params", "woocommerce_params"]),
    ("magento", &["mage.cookies", "requirejs-config.js"]),
    ("prestashop", &["/modules/ps_", "var prestashop ="]),
    ("opencart", &["catalog/view/theme", "route=common/home", "ocsessid"]),
    ("bigcommerce", &["bigcommerce.com"]),
    ("shopware", &["sw-csrf-token", "/bundles/storefront/"]),
    ("wordpress", &["/wp-content/", "/wp-includes/", "api.w.org/"]),
    ("cloudflare", &["challenges.cloudflare.com"]),
    ("wix", &["static.wixstatic.com", "parastorage.com"]),
    ("squarespace", &["static1.squarespace.com", "squarespace-cdn.com"]),
    ("hubspot", &["js.hs-scripts.com", "hsforms.net"]),
    ("sanity", &["cdn.sanity.io"]),
    ("contentful", &["images.ctfassets.net"]),
    ("umbraco", &["/umbraco/api"]),
    ("sitecore", &["edge.sitecorecloud.io", "sc_analytics_global_cookie"]),
    ("sentry", &[".sentry-cdn.com/", "ingest.sentry.io", "ingest.us.sentry.io", "ingest.de.sentry.io"]),
    ("aws-s3", &[".amazonaws.com/"]),
    ("ga4", &["googletagmanager.com/gtag/js"]),
    ("legacy-ua", &["google-analytics.com/analytics.js"]),
    ("angular", &["_ngcontent-", "ɵɵdefinecomponent", "@angular/core", "ng-version="]),
    ("vite", &["/@vite/client", "__vite_plugin_react_preamble_installed__", "__vite__mapdeps", "vite:preloaderror"]),
    ("supabase", &[".supabase.co", "@supabase/supabase-js", "cdn.supabase.com"]),
    ("firebase", &["firebase.min.js", "firebasejs/", "__firebase_defaults__", "firebaseio.com", "firebaseapp.com"]),
];

fn is_header_or_title_only_tech(name: &str) -> bool {
    matches!(
        name,
        "vercel" | "netlify" | "railway" | "render" | "flyio" | "bunny" | "heroku" | "azure"
            | "fastly" | "akamai" | "aws-cloudfront" | "github-pages" | "deno-deploy" | "imperva"
            | "sucuri" | "nginx" | "openresty" | "caddy" | "varnish" | "litespeed" | "apache"
            | "iis" | "tomcat" | "jetty" | "hono" | "rails" | "django" | "laravel" | "strapi"
            | "directus" | "statamic" | "craft-cms" | "grafana" | "prometheus" | "kibana"
            | "uptime-kuma" | "zabbix" | "jenkins" | "gitlab" | "harbor" | "argocd" | "rancher"
            | "portainer" | "sonarqube" | "keycloak" | "jira" | "confluence" | "redmine"
            | "metabase" | "superset" | "airflow" | "mlflow" | "jupyterhub" | "discourse"
            | "mediawiki" | "phpmyadmin" | "adminer" | "rabbitmq" | "consul" | "nopcommerce"
            | "shift4shop" | "vtex" | "docusaurus" | "gitbook" | "mkdocs" | "vitepress" | "ghost"
            | "joomla" | "drupal" | "payload-cms" | "webflow" | "framer" | "astro"
    )
}

fn has_prefixed_id(src: &str, prefix: &str, min_len: usize, max_len: usize, require_digit: bool, digits_only: bool) -> bool {
    let bytes = src.as_bytes();
    let pbytes = prefix.as_bytes();
    let plen = pbytes.len();
    let mut i = 0;
    while i + plen + min_len <= bytes.len() {
        if let Some(rel) = src[i..].find(prefix) {
            let pos = i + rel;
            let prev_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
            let start = pos + plen;
            let mut end = start;
            let mut saw_digit = false;
            while end < bytes.len() {
                let b = bytes[end];
                let ok = if digits_only {
                    b.is_ascii_digit()
                } else {
                    b.is_ascii_uppercase() || b.is_ascii_digit()
                };
                if !ok {
                    break;
                }
                if b.is_ascii_digit() {
                    saw_digit = true;
                }
                end += 1;
            }
            let len = end - start;
            let next_ok = end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
            if prev_ok && next_ok && (min_len..=max_len).contains(&len) && (!require_digit || saw_digit) {
                return true;
            }
            i = pos + 1;
        } else {
            break;
        }
    }
    false
}

fn has_legacy_ua_id(src: &str) -> bool {
    let bytes = src.as_bytes();
    let mut i = 0;
    while let Some(rel) = src[i..].find("UA-") {
        let pos = i + rel;
        let prev_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let mut cur = pos + 3;
        let d1_start = cur;
        while cur < bytes.len() && bytes[cur].is_ascii_digit() {
            cur += 1;
        }
        let d1_len = cur - d1_start;
        if prev_ok && (4..=10).contains(&d1_len) && cur < bytes.len() && bytes[cur] == b'-' {
            cur += 1;
            let d2_start = cur;
            while cur < bytes.len() && bytes[cur].is_ascii_digit() {
                cur += 1;
            }
            let d2_len = cur - d2_start;
            let next_ok = cur == bytes.len() || !bytes[cur].is_ascii_alphanumeric();
            if (1..=4).contains(&d2_len) && next_ok {
                return true;
            }
        }
        i = pos + 1;
    }
    false
}

fn visible_text_len_light(low: &str) -> usize {
    let mut out = 0usize;
    let bytes = low.as_bytes();
    let mut i = 0;
    let mut in_tag = false;
    while i < bytes.len() {
        let rest = &low[i..];
        if !in_tag {
            for skip in ["<head", "<script", "<style", "<noscript"] {
                if rest.starts_with(skip) {
                    let close = format!("</{}>", &skip[1..]);
                    if let Some(end_rel) = rest.find(&close) {
                        i += end_rel + close.len();
                        break;
                    }
                }
            }
            if i >= bytes.len() {
                break;
            }
        }
        let b = bytes[i];
        if b == b'<' {
            in_tag = true;
        } else if b == b'>' {
            in_tag = false;
        } else if !in_tag && !b.is_ascii_whitespace() {
            out += 1;
        }
        i += 1;
    }
    out
}

fn has_any_script_or_modulepreload(low: &str) -> bool {
    let mut offset = 0;
    while let Some(rel) = low[offset..].find("<script") {
        let start = offset + rel;
        let Some(gt) = low[start..].find('>') else { break };
        if low[start..start + gt].contains("src=") {
            return true;
        }
        offset = start + gt + 1;
    }
    low.contains("modulepreload") && low.contains("href=")
}

fn is_spa_html(low: &str) -> bool {
    let sample = utf8_prefix(low, 100_000);
    if !has_any_script_or_modulepreload(sample) {
        return false;
    }
    const SPA_MARKERS: &[&str] = &[
        "id=\"root\"", "id='root'", "id=\"app\"", "id='app'",
        "id=\"__next\"", "id='__next'", "id=\"__nuxt\"", "id='__nuxt'",
        "id=\"___gatsby\"", "id='___gatsby'", "id=\"svelte\"", "id='svelte'",
        "id=\"q-app\"", "id='q-app'", "<app-root",
        "self.__next_f.push", "__next_data__", "__nuxt__",
        "__sveltekit_", "__remixcontext", "/_next/static/", "/_nuxt/", "/_app/immutable/",
    ];
    if any_contains(sample, SPA_MARKERS) {
        return true;
    }
    if let Some(ns) = sample.find("<noscript") {
        if let Some(end) = sample[ns..].find("</noscript>") {
            let inner = &sample[ns..ns + end];
            if any_contains(inner, &["enable javascript", "javascript is required", "javascript required", "without javascript"]) {
                return true;
            }
        }
    }
    if !sample.contains("type=\"module\"") && !sample.contains("type='module'") {
        return false;
    }
    visible_text_len_light(sample) < 400
}

fn is_skipped_js_asset(path_lower: &str) -> bool {
    if [".map", ".css", ".json", ".png", ".jpg", ".jpeg", ".svg", ".webp", ".woff", ".woff2", ".ico"]
        .iter()
        .any(|ext| path_lower.ends_with(ext))
    {
        return true;
    }
    const SKIP_TOKENS: &[&str] = &[
        "polyfill", "modernizr", "analytics.js", "gtag", "gtm.js", "fbevents", "jquery",
        "bootstrap", "popper", "recaptcha", "hcaptcha", "turnstile", "cookiebot", "onetrust",
    ];
    SKIP_TOKENS.iter().any(|tok| path_lower.contains(tok))
}

fn is_priority_app_bundle(path_lower: &str) -> bool {
    const PRIORITY_TOKENS: &[&str] = &[
        "/_next/static/chunks/app/", "/_next/static/chunks/pages/", "/static/js/main",
        "/assets/index", "/assets/app", "/assets/main", "/main", "/index",
        "/app.", "/app-", "/bundle", "/entry", "/client",
    ];
    PRIORITY_TOKENS.iter().any(|tok| path_lower.contains(tok))
}

fn extract_spa_script_urls(html: &str, low: &str, base_url: &str, root_domain: &str) -> Vec<String> {
    let Ok(base) = url::Url::parse(base_url) else {
        return Vec::new();
    };
    let Some(base_host) = base.host_str().map(|h| h.to_lowercase()) else {
        return Vec::new();
    };
    let base_bare = base_host.strip_prefix("www.").unwrap_or(&base_host);
    let root_low = root_domain.trim().to_lowercase();
    let sample_html = utf8_prefix(html, MAX_CRAWL_BODY_BYTES);
    let sample_low = utf8_prefix(low, MAX_CRAWL_BODY_BYTES);

    let mut raw_candidates = Vec::new();
    let mut offset = 0;
    while let Some(rel) = sample_low[offset..].find("<script") {
        let start = offset + rel;
        let Some(gt) = sample_low[start..].find('>') else { break };
        let tag_end = start + gt + 1;
        let tag_low = &sample_low[start..tag_end];
        let tag_orig = if sample_html.is_char_boundary(start) && sample_html.is_char_boundary(tag_end) {
            &sample_html[start..tag_end]
        } else {
            tag_low
        };
        if let Some(src) = get_html_attr(tag_orig, tag_low, "src") {
            raw_candidates.push(src);
        }
        offset = tag_end;
    }
    offset = 0;
    while let Some(rel) = sample_low[offset..].find("<link") {
        let start = offset + rel;
        let Some(gt) = sample_low[start..].find('>') else { break };
        let tag_end = start + gt + 1;
        let tag_low = &sample_low[start..tag_end];
        let tag_orig = if sample_html.is_char_boundary(start) && sample_html.is_char_boundary(tag_end) {
            &sample_html[start..tag_end]
        } else {
            tag_low
        };
        if let Some(rel_attr) = get_html_attr(tag_orig, tag_low, "rel") {
            if rel_attr.to_lowercase().contains("modulepreload") {
                if let Some(href) = get_html_attr(tag_orig, tag_low, "href") {
                    raw_candidates.push(href);
                }
            }
        }
        offset = tag_end;
    }

    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in raw_candidates {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with("data:") || raw.starts_with("javascript:") {
            continue;
        }
        let Ok(resolved) = base.join(raw) else { continue };
        if !matches!(resolved.scheme(), "http" | "https") {
            continue;
        }
        let Some(host) = resolved.host_str().map(|h| h.to_lowercase()) else { continue };
        let host_bare = host.strip_prefix("www.").unwrap_or(&host);
        let same_site = host_bare == base_bare
            || (!root_low.is_empty()
                && (host_bare == root_low || host_bare.ends_with(&format!(".{root_low}"))));
        if !same_site {
            continue;
        }
        let path_low = resolved.path().to_lowercase();
        if is_skipped_js_asset(&path_low) {
            continue;
        }
        let url_str = resolved.to_string();
        if !seen.insert(url_str.clone()) {
            continue;
        }
        if is_priority_app_bundle(&path_low) {
            primary.push(url_str);
        } else {
            secondary.push(url_str);
        }
    }
    primary.extend(secondary);
    primary.truncate(MAX_SPA_JS_FILES);
    primary
}

fn is_js_content_type(content_type: &str, url: &str) -> bool {
    let ct = content_type.trim().to_lowercase();
    if ct.contains("html") || ct.contains("image/") || ct.contains("font/") || ct.contains("css") {
        return false;
    }
    if ct.contains("javascript") || ct.contains("ecmascript") {
        return true;
    }
    if ct.is_empty() || ct.contains("text/plain") || ct.contains("octet-stream") {
        let path = url::Url::parse(url)
            .ok()
            .map(|u| u.path().to_lowercase())
            .unwrap_or_else(|| url.to_lowercase());
        return path.ends_with(".js") || path.ends_with(".mjs") || path.ends_with(".cjs");
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn scan_js_bundle_content(
    js_body: &str,
    detected: &mut Vec<String>,
    chat_kinds: &mut BTreeSet<String>,
    chat_providers: &mut BTreeSet<String>,
    has_chat_widget: &mut String,
    ad_pixels: &mut Vec<String>,
    whatsapp_phone: &mut String,
    social_links: &mut Vec<String>,
    emails_set: &mut BTreeSet<String>,
    email_source: &mut String,
) {
    let sample = utf8_prefix(js_body, MAX_SPA_JS_BYTES);
    let low = sample.to_lowercase();
    let mut push_tech = |name: &str| {
        if !detected.iter().any(|t| t == name) {
            detected.push(name.to_owned());
        }
    };
    for (name, needles) in TECH_RULES {
        if is_header_or_title_only_tech(name) || JS_OVERRIDE_RULES.iter().any(|(ov, _)| ov == name) {
            continue;
        }
        if any_contains(&low, needles) {
            push_tech(name);
        }
    }
    for (name, needles) in JS_OVERRIDE_RULES {
        if any_contains(&low, needles) {
            push_tech(name);
        }
    }
    if has_prefixed_id(sample, "G-", 8, 12, true, false) {
        push_tech("ga4");
    }
    if has_legacy_ua_id(sample) {
        push_tech("legacy-ua");
    }
    apply_implied_techs(detected);

    for (prov, kind, needles) in CHAT_RULES {
        let matched = if *prov == "floating-whatsapp" {
            low.contains("whatsapp-chat-button") || (low.contains("elfsight") && low.contains("whatsapp"))
        } else {
            any_contains(&low, needles)
        };
        if matched {
            chat_kinds.insert((*kind).to_owned());
            chat_providers.insert((*prov).to_owned());
            if *kind != "whatsapp_link" {
                *has_chat_widget = "yes".to_owned();
            }
        }
    }
    for (px, needles) in AD_RULES {
        let hit = if *px == "google-ads" {
            has_prefixed_id(sample, "AW-", 8, 12, true, true)
                || low.contains("googleadservices.com/pagead/conversion")
        } else {
            any_contains(&low, needles)
        };
        if hit && !ad_pixels.iter().any(|p| p == px) {
            ad_pixels.push((*px).to_owned());
        }
    }
    if whatsapp_phone.is_empty() {
        *whatsapp_phone = extract_whatsapp_phone(&low);
    }
    if social_links.len() < 4 {
        for url in extract_social_links(&low) {
            if !social_links.iter().any(|s| s == &url) {
                social_links.push(url);
                if social_links.len() >= 4 {
                    break;
                }
            }
        }
    }
    if emails_set.is_empty() {
        let found = extract_emails_light(&low);
        if !found.is_empty() {
            *emails_set = found;
            *email_source = "js_bundle".to_owned();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_and_scan_spa_js(
    client: &reqwest::Client,
    html: &str,
    html_low: &str,
    final_url: &str,
    root_domain: &str,
    detected: &mut Vec<String>,
    chat_kinds: &mut BTreeSet<String>,
    chat_providers: &mut BTreeSet<String>,
    has_chat_widget: &mut String,
    ad_pixels: &mut Vec<String>,
    whatsapp_phone: &mut String,
    social_links: &mut Vec<String>,
    emails_set: &mut BTreeSet<String>,
    email_source: &mut String,
) {
    if !is_spa_html(html_low) {
        return;
    }
    let script_urls = extract_spa_script_urls(html, html_low, final_url, root_domain);
    if script_urls.is_empty() {
        return;
    }
    let mut total_bytes = 0usize;
    for js_url in script_urls {
        let remaining = MAX_SPA_JS_TOTAL_BYTES.saturating_sub(total_bytes);
        if remaining < 1024 || !is_safe_callback_url(&js_url).await {
            continue;
        }
        let Ok(jr) = client.get(&js_url).timeout(Duration::from_secs(5)).send().await else {
            continue;
        };
        if !jr.status().is_success() {
            continue;
        }
        let jct = jr
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !is_js_content_type(jct, jr.url().as_str()) {
            continue;
        }
        let js_body = read_body_capped(jr, MAX_SPA_JS_BYTES.min(remaining)).await;
        if js_body.is_empty() {
            continue;
        }
        total_bytes += js_body.len();
        scan_js_bundle_content(
            &js_body,
            detected,
            chat_kinds,
            chat_providers,
            has_chat_widget,
            ad_pixels,
            whatsapp_phone,
            social_links,
            emails_set,
            email_source,
        );
    }
}

async fn crawl_single(client: &reqwest::Client, target: CrawlHostTarget) -> NodeCrawlResult {
    let host = target.hostname.trim().to_lowercase();
    let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let tag = platform_tag();

    let mut resolved_ips = Vec::new();
    let blocked = host.is_empty()
        || host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.parse::<IpAddr>().is_ok();
    if !blocked {
        if let Ok(Ok(addrs)) = tokio::time::timeout(
            Duration::from_secs(4),
            tokio::net::lookup_host((host.as_str(), 443)),
        )
        .await
        {
            let mut seen = BTreeSet::new();
            for a in addrs {
                if is_private_ip(a.ip()) {
                    return NodeCrawlResult {
                        audit: LiveAuditRow {
                            hostname: host.clone(),
                            tech_2018: tag.into(),
                            detections_2018: target.detections,
                            status_code: 0,
                            final_url: String::new(),
                            is_https: 0,
                            ttfb_ms: 0,
                            title: String::new(),
                            generator: String::new(),
                            detected_techs: String::new(),
                            emails: String::new(),
                            contact_links: String::new(),
                            issues: "PRIVATE_TARGET_BLOCKED".into(),
                            state: "blocked_ssrf".into(),
                            error: "Private IP refused".into(),
                            scanned_at: now,
                            has_chat_widget: Some("no".into()),
                            chat_kinds: Some(String::new()),
                            chat_providers: Some(String::new()),
                            widget_evidence: Some(String::new()),
                            email_source: Some(String::new()),
                            whatsapp_phone: Some(String::new()),
                            ad_pixels: Some(String::new()),
                            social_links: Some(String::new()),
                            business_address: Some(String::new()),
                            business_city: Some(String::new()),
                            business_country: Some(String::new()),
                            maps_url: Some(String::new()),
                            geo_lat_lng: Some(String::new()),
                            meta_description: Some(String::new()),
                            expired_check: None,
                        },
                        resolved_ips: None,
                    };
                }
                let s = a.ip().to_string();
                if seen.insert(s.clone()) && resolved_ips.len() < 6 {
                    resolved_ips.push(s);
                }
            }
        }
    } else {
        return NodeCrawlResult {
            audit: LiveAuditRow {
                hostname: host,
                tech_2018: tag.into(),
                detections_2018: target.detections,
                status_code: 0,
                final_url: String::new(),
                is_https: 0,
                ttfb_ms: 0,
                title: String::new(),
                generator: String::new(),
                detected_techs: String::new(),
                emails: String::new(),
                contact_links: String::new(),
                issues: "PRIVATE_TARGET_BLOCKED".into(),
                state: "blocked_ssrf".into(),
                error: "Invalid/private target".into(),
                scanned_at: now,
                has_chat_widget: Some("no".into()),
                chat_kinds: Some(String::new()),
                chat_providers: Some(String::new()),
                widget_evidence: Some(String::new()),
                email_source: Some(String::new()),
                whatsapp_phone: Some(String::new()),
                ad_pixels: Some(String::new()),
                social_links: Some(String::new()),
                business_address: Some(String::new()),
                business_city: Some(String::new()),
                business_country: Some(String::new()),
                maps_url: Some(String::new()),
                geo_lat_lng: Some(String::new()),
                meta_description: Some(String::new()),
                expired_check: None,
            },
            resolved_ips: None,
        };
    }

    let t0 = Instant::now();
    let mut status_code = 0i64;
    let mut final_url = String::new();
    let mut is_https = 0i64;
    let mut ttfb_ms = 0i64;
    let mut title = String::new();
    let mut generator = String::new();
    let mut detected: Vec<String> = Vec::new();
    let mut emails_set: BTreeSet<String> = BTreeSet::new();
    let mut issues: Vec<String> = Vec::new();
    let mut state = "dead".to_owned();
    let mut error = String::new();
    let mut has_chat_widget = "no".to_owned();
    let mut chat_kinds: BTreeSet<String> = BTreeSet::new();
    let mut chat_providers: BTreeSet<String> = BTreeSet::new();
    let mut whatsapp_phone = String::new();
    let mut ad_pixels: Vec<String> = Vec::new();
    let mut social_links: Vec<String> = Vec::new();
    let mut location = BusinessLocation::default();
    let mut meta_description = String::new();
    let mut email_source = String::new();

    let mut resp_opt = None;
    for scheme in ["https", "http"] {
        match client.get(format!("{scheme}://{host}")).send().await {
            Ok(r) => {
                ttfb_ms = t0.elapsed().as_millis() as i64;
                resp_opt = Some(r);
                break;
            }
            Err(e) => {
                error = if e.is_timeout() {
                    "Timeout".into()
                } else {
                    "ConnectError".into()
                };
                if scheme == "https" {
                    issues.push("HTTPS_FAILED".into());
                }
            }
        }
    }

    if let Some(resp) = resp_opt {
        status_code = resp.status().as_u16() as i64;
        final_url = resp.url().to_string();
        is_https = if final_url.starts_with("https://") {
            1
        } else {
            0
        };
        let headers_low = resp
            .headers()
            .iter()
            .map(|(k, v)| format!("{}: {}", k.as_str(), v.to_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        let body = read_body_capped(resp, MAX_CRAWL_BODY_BYTES).await;
        let head = utf8_prefix(&body, 140_000);
        let head_low = head.to_lowercase();
        title = extract_title(head, &head_low);
        generator = extract_generator(head, &head_low);
        location = extract_business_location(head, &head_low);
        meta_description = extract_meta_description(head, &head_low);

        let blob = format!("{headers_low}\n{}", utf8_prefix(&head_low, 110_000));
        for (name, needles) in TECH_RULES {
            if any_contains(&blob, needles) {
                detected.push((*name).to_owned());
            }
        }
        apply_implied_techs(&mut detected);

        for (prov, kind, needles) in CHAT_RULES {
            if any_contains(&blob, needles) {
                chat_kinds.insert((*kind).to_owned());
                chat_providers.insert((*prov).to_owned());
                if *kind != "whatsapp_link" {
                    has_chat_widget = "yes".to_owned();
                }
            }
        }

        for (px, needles) in AD_RULES {
            if any_contains(&blob, needles) {
                ad_pixels.push((*px).to_owned());
            }
        }

        whatsapp_phone = extract_whatsapp_phone(&head_low);
        social_links = extract_social_links(&head_low);
        emails_set = extract_emails_light(&head_low);
        if !emails_set.is_empty() {
            email_source = "homepage".to_owned();
        }

        let waf_blob = format!(
            "{headers_low}\n{}\n{}",
            title.to_lowercase(),
            utf8_prefix(&head_low, 10_000)
        );
        let is_waf = matches!(status_code, 401 | 403 | 429 | 503)
            && any_contains(
                &waf_blob,
                &[
                    "cf-mitigated: challenge",
                    "just a moment...",
                    "attention required!",
                    "checking your browser",
                    "datadome",
                    "perimeterx",
                    "incapsula",
                    "akamai",
                ],
            );
        let is_parked = any_contains(
            &waf_blob,
            &[
                "domain is for sale",
                "domain for sale",
                "buy this domain",
                "sedoparking",
                "afternic",
                "hugedomains",
                "bodis.com",
                "parkingcrew",
            ],
        );

        if status_code >= 200 && status_code < 400 && !is_waf && !is_parked {
            let root_dom = parse_root_and_tld(&host)
                .map(|(r, _)| r)
                .unwrap_or_else(|| host.clone());
            let body_low = body.to_lowercase();
            fetch_and_scan_spa_js(
                client,
                &body,
                &body_low,
                &final_url,
                &root_dom,
                &mut detected,
                &mut chat_kinds,
                &mut chat_providers,
                &mut has_chat_widget,
                &mut ad_pixels,
                &mut whatsapp_phone,
                &mut social_links,
                &mut emails_set,
                &mut email_source,
            )
            .await;
        }

        if is_waf {
            state = "live_waf_protected".into();
        } else if status_code >= 500 {
            state = "broken_5xx".into();
            issues.push("BROKEN_5XX".into());
        } else if status_code >= 400 {
            state = "http_error".into();
        } else if is_parked {
            state = "parked".into();
            issues.push("PARKED".into());
        } else {
            state = "alive".into();
        }
        if is_https == 0 {
            issues.push("NO_HTTPS".into());
        }
        if ttfb_ms > 2500 {
            issues.push("SLOW_TTFB".into());
        }
        error.clear();
    }

    let mut expired_check = None;
    if state == "dead"
        && let Some(ec) = check_expired_safe(client, &host, target.detections).await
    {
        if ec.verdict == "AVAILABLE" {
            state = "expired_available".into();
            issues.push("EXPIRED_AVAILABLE".into());
        }
        expired_check = Some(ec);
    }

    let emails_str = emails_set.into_iter().collect::<Vec<_>>().join(",");

    NodeCrawlResult {
        audit: LiveAuditRow {
            hostname: host,
            tech_2018: tag.into(),
            detections_2018: target.detections,
            status_code,
            final_url,
            is_https,
            ttfb_ms,
            title,
            generator,
            detected_techs: detected.join(","),
            emails: emails_str,
            contact_links: String::new(),
            issues: issues.join(","),
            state,
            error,
            scanned_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            has_chat_widget: Some(has_chat_widget),
            chat_kinds: Some(chat_kinds.into_iter().collect::<Vec<_>>().join(";")),
            chat_providers: Some(chat_providers.into_iter().collect::<Vec<_>>().join(";")),
            widget_evidence: Some(String::new()),
            email_source: Some(email_source),
            whatsapp_phone: Some(whatsapp_phone),
            ad_pixels: Some(ad_pixels.join(",")),
            social_links: Some(social_links.join(";")),
            business_address: Some(location.address),
            business_city: Some(location.city),
            business_country: Some(location.country),
            maps_url: Some(location.maps_url),
            geo_lat_lng: Some(location.geo_lat_lng),
            meta_description: Some(meta_description),
            expired_check,
        },
        resolved_ips: if resolved_ips.is_empty() {
            None
        } else {
            Some(resolved_ips)
        },
    }
}

async fn execute_signed_task(
    client: &reqwest::Client,
    signing_key: &SigningKey,
    task: SignedCrawlTask,
    concurrency: usize,
) -> SubmitTaskBody {
    let results: Vec<NodeCrawlResult> = stream::iter(task.hosts.into_iter().take(50))
        .map(|t| crawl_single(client, t))
        .buffer_unordered(concurrency.max(1))
        .collect()
        .await;

    let node_pk = hex::encode(signing_key.verifying_key().to_bytes());
    let ts = Utc::now().timestamp_millis();
    let summary = results
        .iter()
        .map(|r| {
            format!(
                "{}:{}:{}",
                r.audit.hostname, r.audit.state, r.audit.status_code
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    let digest = sha256_hex(&summary);
    let msg = format!("submit|{}|{}|{}|{}", task.task_id, node_pk, ts, digest);
    let sig = crypto::sign_message(signing_key, msg.as_bytes());

    SubmitTaskBody {
        task_id: task.task_id,
        node_pubkey: node_pk,
        timestamp: ts,
        results,
        signature: sig,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_prefix_never_panics_on_multibyte_boundaries() {
        let ru = "Привет мир — магазин электроники";
        for n in 0..=ru.len() + 4 {
            let sliced = utf8_prefix(ru, n);
            assert!(sliced.len() <= n);
        }
    }

    #[test]
    fn extractors_parse_title_email_whatsapp_and_socials() {
        let html = r#"<html><head><title>  Demo   Store </title></head><body>
            Contact hello@demostore.in or sales@demostore.in (ignore logo@2x.png)
            <a href="https://wa.me/+919876543210">Chat</a>
            <a href="https://instagram.com/demostore_in">IG</a>
        </body></html>"#;
        let low = html.to_lowercase();
        assert_eq!(extract_title(html, &low), "Demo Store");
        let emails = extract_emails_light(&low);
        assert!(emails.contains("hello@demostore.in"));
        assert!(emails.contains("sales@demostore.in"));
        assert!(!emails.iter().any(|e| e.ends_with(".png")));
        assert_eq!(extract_whatsapp_phone(&low), "+919876543210");
        assert_eq!(
            extract_social_links(&low),
            vec!["https://instagram.com/demostore_in".to_owned()]
        );
    }

    #[test]
    fn coordinator_whitelist_rejects_unknown_keys() {
        let task = SignedCrawlTask {
            task_id: "task_test_1".into(),
            coordinator_pubkey: "0".repeat(64),
            timestamp: Utc::now().timestamp_millis(),
            hosts: vec![CrawlHostTarget {
                hostname: "example.com".into(),
                detections: 100,
            }],
            callback_url: None,
        };
        assert!(verify_coordinator_task(&task, &"0".repeat(128)).is_err());
    }

    #[test]
    fn extract_meta_description_enforces_google_snippet_length() {
        let too_short = r#"<meta name="description" content="Welcome to our shop">"#;
        assert_eq!(extract_meta_description(too_short, &too_short.to_lowercase()), "");

        let good = r#"<meta name="description" content="Sri Balaji Book Shop in Ramanathapuram offering school textbooks, Tamil novels, &amp; exam guides.">"#;
        let parsed = extract_meta_description(good, &good.to_lowercase());
        assert!(parsed.contains("Ramanathapuram") && parsed.contains('&'));
        assert!(parsed.chars().count() <= 160);

        let reversed = r#"<meta content="Trusted independent bookstore in Ramanathapuram since 1984 with home delivery across Tamil Nadu." name="description">"#;
        assert!(extract_meta_description(reversed, &reversed.to_lowercase()).starts_with("Trusted independent bookstore"));

        let long_ok = format!(r#"<meta name="description" content="{}">"#, "book shop ramanathapuram ".repeat(9));
        let trimmed = extract_meta_description(&long_ok, &long_ok.to_lowercase());
        assert!(!trimmed.is_empty() && trimmed.chars().count() <= 162);

        let spam = format!(r#"<meta name="description" content="{}">"#, "keyword ".repeat(60));
        assert_eq!(extract_meta_description(&spam, &spam.to_lowercase()), "");
    }

    #[test]
    fn extract_business_location_parses_jsonld_and_maps_links() {
        let html = r#"
        <html><head>
        <meta name="generator" content="WordPress 6.6">
        <script type="application/ld+json">
        {"@context":"https://schema.org","@graph":[
          {"@type":"LocalBusiness","name":"Acme Coffee",
           "address":{"@type":"PostalAddress","streetAddress":"123 Main St","addressLocality":"Austin","addressRegion":"TX","postalCode":"78701","addressCountry":"us"},
           "geo":{"@type":"GeoCoordinates","latitude":30.2672,"longitude":-97.7431}}
        ]}
        </script>
        </head><body><a href="https://www.google.com/maps/place/Acme/@30.2672,-97.7431,15z">Find us</a></body></html>"#;
        let low = html.to_lowercase();
        assert_eq!(extract_generator(html, &low), "WordPress 6.6");
        let loc = extract_business_location(html, &low);
        assert_eq!(loc.address, "123 Main St, Austin, TX, 78701, us");
        assert_eq!(loc.city, "Austin");
        assert_eq!(loc.country, "US");
        assert_eq!(loc.geo_lat_lng, "30.2672,-97.7431");
        assert!(loc.maps_url.contains("google.com/maps/place/Acme"));

        let maps_only = r#"<a href="https://maps.google.com/maps/@37.7749,-122.4194,14z">Map</a>"#;
        let loc2 = extract_business_location(maps_only, &maps_only.to_lowercase());
        assert_eq!(loc2.geo_lat_lng, "37.7749,-122.4194");
        assert!(loc2.address.is_empty());

        let empty = extract_business_location("<html><body>Hello</body></html>", "<html><body>hello</body></html>");
        assert_eq!(empty, BusinessLocation::default());
    }

    #[test]
    fn spa_js_detection_zero_regex_matches_signals_without_copy_false_positives() {
        let vite_react = r#"<!doctype html><html><head><script type="module" src="/assets/index-abc123.js"></script></head><body><div id="root"></div></body></html>"#;
        assert!(is_spa_html(&vite_react.to_lowercase()));
        let rich_ssr = format!(
            r#"<html><body><main>{}</main><script src="/theme.js"></script></body></html>"#,
            "High quality coffee beans roasted fresh daily in Austin Texas. ".repeat(15)
        );
        assert!(!is_spa_html(&rich_ssr.to_lowercase()));

        let html = r#"<html><head>
          <script src="https://cdn.shopify.com/s/files/theme.js"></script>
          <script src="/assets/jquery-3.7.1.min.js"></script>
          <script src="/assets/index-xyz.js"></script>
          <link href="https://static.acme.org/assets/app-main.js" rel="modulepreload">
          <script src="/assets/vendor-abc.js"></script>
          <script src="/assets/index-xyz.js.map"></script>
        </head><body><div id="root"></div></body></html>"#;
        let urls = extract_spa_script_urls(html, &html.to_lowercase(), "https://www.acme.org/", "acme.org");
        assert_eq!(
            urls,
            vec![
                "https://www.acme.org/assets/index-xyz.js",
                "https://static.acme.org/assets/app-main.js",
                "https://www.acme.org/assets/vendor-abc.js",
            ]
        );
        assert!(!is_js_content_type("text/html; charset=utf-8", "https://a.com/assets/index.js"));
        assert!(is_js_content_type("application/javascript", "https://a.com/app.js"));

        let js = r#"
          const copy = "Magento WooCommerce Shopify PrestaShop g-container G-ANALYTICS server: nginx aw-wrapper";
          import "react-dom/client"; const v = "vite:preloadError";
          const db = "https://xyz.supabase.co/rest/v1";
          const pay = "https://js.stripe.com/v3";
          const chat = "https://widget.intercom.io/widget/abc";
          const ga = "G-AB12CD34EF";
          const ua = "UA-123456-7";
          const mail = "hello@acmespa.org";
          const junk = "dev@test.com";
        "#;
        let mut detected = Vec::new();
        let mut chat_kinds = BTreeSet::new();
        let mut chat_providers = BTreeSet::new();
        let mut has_chat = "no".to_owned();
        let mut pixels = Vec::new();
        let mut wa_phone = String::new();
        let mut social = Vec::new();
        let mut emails = BTreeSet::new();
        let mut email_source = String::new();
        scan_js_bundle_content(
            js, &mut detected, &mut chat_kinds, &mut chat_providers,
            &mut has_chat, &mut pixels, &mut wa_phone, &mut social,
            &mut emails, &mut email_source,
        );
        for expected in ["react", "vite", "supabase", "stripe", "ga4", "legacy-ua"] {
            assert!(detected.contains(&expected.to_owned()), "missing {expected} in {detected:?}");
        }
        for forbidden in ["magento", "woocommerce", "shopify", "prestashop", "nginx"] {
            assert!(!detected.contains(&forbidden.to_owned()), "false positive {forbidden} in {detected:?}");
        }
        assert!(chat_providers.contains("intercom"));
        assert_eq!(has_chat, "yes");
        assert!(emails.contains("hello@acmespa.org") && !emails.contains("dev@test.com"));
        assert_eq!(email_source, "js_bundle");
    }
}
