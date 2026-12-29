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
    "sentry.io",
    "wixpress.com",
    "w3.org",
    "schema.org",
    "googleusercontent.com",
    "gstatic.com",
    "googleapis.com",
];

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
            .unwrap_or(1)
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

fn any_contains(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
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
        let body = resp.text().await.unwrap_or_default();
        let head = utf8_prefix(&body, 140_000);
        let head_low = head.to_lowercase();
        title = extract_title(head, &head_low);

        let blob = format!("{headers_low}\n{}", utf8_prefix(&head_low, 110_000));
        const TECH_RULES: &[(&str, &[&str])] = &[
            ("shopify", &["cdn.shopify.com", "x-shopid", "x-shopify-stage", "shopify.theme"]),
            ("woocommerce", &["woocommerce", "/wp-content/plugins/woocommerce"]),
            ("wordpress", &["/wp-content/", "/wp-includes/", "content=\"wordpress", "content='wordpress"]),
            ("magento", &["mage.cookies", "x-magento-", "magento"]),
            ("prestashop", &["prestashop", "/modules/ps_"]),
            ("opencart", &["catalog/view/theme", "route=common/home", "opencart"]),
            ("drupal", &["drupal.settings", "/sites/default/files", "x-generator: drupal"]),
            ("webflow", &["website-files.com", "data-wf-site"]),
            ("wix", &["static.wixstatic.com", "x-wix-request-id"]),
            ("squarespace", &["static1.squarespace.com", "squarespace-cdn.com"]),
            ("bigcommerce", &["bigcommerce.com"]),
            ("nextjs", &["__next_data__", "/_next/static/"]),
            ("cloudflare", &["server: cloudflare", "cf-ray:"]),
            ("ga4", &["googletagmanager.com/gtag/js"]),
            ("legacy-ua", &["google-analytics.com/analytics.js"]),
        ];
        for (name, needles) in TECH_RULES {
            if any_contains(&blob, needles) {
                detected.push((*name).to_owned());
            }
        }

        const CHAT_RULES: &[(&str, &str, &[&str])] = &[
            ("tawk.to", "live_chat", &["embed.tawk.to"]),
            ("zendesk", "live_chat", &["static.zdassets.com", "v2.zopim.com"]),
            ("freshchat", "live_chat", &["wchat.freshchat.com", "fw-cdn.com"]),
            ("intercom", "live_chat", &["widget.intercom.io"]),
            ("crisp", "live_chat", &["client.crisp.chat"]),
            ("tidio", "live_chat", &["code.tidio.co"]),
            ("drift", "live_chat", &["js.driftt.com"]),
            ("ada", "live_chat", &["static.ada.support"]),
            ("shopify-inbox", "live_chat", &["shopify-chat-app", "shopifycloud.com/shopify-chat"]),
            ("hubspot-chat", "live_chat", &["js.hs-scripts.com", "hubspot-messages-iframe"]),
            ("floating-whatsapp", "whatsapp_widget", &["whatsapp-chat-button", "joinchat", "wa-widget"]),
            ("wa.me", "whatsapp_link", &["wa.me/", "api.whatsapp.com/send"]),
        ];
        for (prov, kind, needles) in CHAT_RULES {
            if any_contains(&blob, needles) {
                chat_kinds.insert((*kind).to_owned());
                chat_providers.insert((*prov).to_owned());
                if *kind != "whatsapp_link" {
                    has_chat_widget = "yes".to_owned();
                }
            }
        }

        const AD_RULES: &[(&str, &[&str])] = &[
            ("meta-pixel", &["connect.facebook.net", "fbevents.js"]),
            ("google-ads", &["googleadservices.com/pagead/conversion"]),
            ("tiktok-pixel", &["analytics.tiktok.com/i18n/pixel"]),
            ("pinterest-tag", &["s.pinimg.com/ct/core.js"]),
            ("linkedin-insight", &["snap.licdn.com/li.lms-analytics/insight.min.js"]),
        ];
        for (px, needles) in AD_RULES {
            if any_contains(&blob, needles) {
                ad_pixels.push((*px).to_owned());
            }
        }

        whatsapp_phone = extract_whatsapp_phone(&head_low);
        social_links = extract_social_links(&head_low);
        emails_set = extract_emails_light(&head_low);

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
    let email_source = if emails_str.is_empty() {
        ""
    } else {
        "homepage"
    }
    .to_owned();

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
            generator: String::new(),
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
}
