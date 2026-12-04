use anyhow::{Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use blake2::{
    Blake2bVar,
    digest::{Update, VariableOutput},
};
use chrono::Utc;
use ed25519_dalek::{Signer, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::models::WalletInfo;
use crate::wallet::validate_kadena_account;

pub const MIN_STAKE_CFLY: f64 = 50_000.0;
pub const CLAIM_COOLDOWN_SECONDS: i64 = 6 * 3600;
pub const GAS_STATION_SENDER: &str = "cyberfly-account-gas";
pub const STAKING_BANK_ACCOUNT: &str = "cyberfly-staking-bank";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KadenaConfig {
    pub network_id: String,
    pub chain_id: String,
    pub api_host: String,
    pub contract_module: String,
    pub token_module: String,
    pub gas_station: String,
}

impl Default for KadenaConfig {
    fn default() -> Self {
        Self {
            network_id: "mainnet01".to_owned(),
            chain_id: "1".to_owned(),
            api_host: "https://api.chainweb-community.org/chainweb/0.0".to_owned(),
            contract_module: "free.cyberfly_node".to_owned(),
            token_module: "free.cyberfly_token".to_owned(),
            gas_station: "free.cyberfly-account-gas-station".to_owned(),
        }
    }
}

impl KadenaConfig {
    pub fn pact_api_url(&self) -> String {
        format!(
            "{}/{}/chain/{}/pact",
            self.api_host.trim_end_matches('/'),
            self.network_id,
            self.chain_id
        )
    }

    pub fn local_url(&self) -> String {
        format!(
            "{}/api/v1/local?preflight=false&signatureVerification=false",
            self.pact_api_url()
        )
    }

    pub fn send_url(&self) -> String {
        format!("{}/api/v1/send", self.pact_api_url())
    }

    pub fn poll_url(&self) -> String {
        format!("{}/api/v1/poll", self.pact_api_url())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PactCapability {
    pub name: String,
    pub args: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCommand {
    pub url: String,
    pub body: String,
    pub request_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRegistrationStatus {
    pub peer_id: Option<String>,
    pub status: String,
    pub multiaddr: String,
    pub account: String,
    pub register_date: Option<String>,
    pub last_active_date: Option<String>,
}

impl NodeRegistrationStatus {
    pub fn is_active(&self) -> bool {
        self.status.eq_ignore_ascii_case("active")
    }

    pub fn from_pact_value(val: &Value) -> Result<Self> {
        let obj = val
            .as_object()
            .ok_or_else(|| anyhow!("expected object for node status"))?;
        Ok(Self {
            peer_id: obj
                .get("peer_id")
                .or_else(|| obj.get("peerId"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            status: obj
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            multiaddr: obj
                .get("multiaddr")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            account: obj
                .get("account")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            register_date: parse_kadena_time(
                obj.get("registered_at")
                    .or_else(|| obj.get("registerDate"))
                    .or_else(|| obj.get("register_date")),
            ),
            last_active_date: parse_kadena_time(
                obj.get("last_updated")
                    .or_else(|| obj.get("lastActiveDate"))
                    .or_else(|| obj.get("last_active_date")),
            ),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RewardInfo {
    pub days: f64,
    pub reward: f64,
}

impl RewardInfo {
    pub fn has_claimable_rewards(&self) -> bool {
        self.reward > 0.0
    }

    pub fn from_pact_value(val: &Value) -> Result<Self> {
        let obj = val
            .as_object()
            .ok_or_else(|| anyhow!("expected object for reward info"))?;
        Ok(Self {
            days: parse_kadena_number(obj.get("days")).unwrap_or(0.0),
            reward: parse_kadena_number(obj.get("reward")).unwrap_or(0.0),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeStakeInfo {
    pub active: bool,
    pub amount: Option<f64>,
    pub staker: Option<String>,
    pub stake_date: Option<String>,
    pub last_claim: Option<String>,
    pub stake_time: Option<String>,
    pub claimed: Option<f64>,
}

impl NodeStakeInfo {
    pub fn from_pact_value(val: &Value) -> Result<Self> {
        let obj = val
            .as_object()
            .ok_or_else(|| anyhow!("expected object for node stake info"))?;
        Ok(Self {
            active: obj.get("active").and_then(Value::as_bool).unwrap_or(false),
            amount: parse_kadena_number(obj.get("amount")),
            staker: obj
                .get("staker")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            stake_date: obj
                .get("stake-date")
                .or_else(|| obj.get("stake_date"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            last_claim: parse_kadena_time(obj.get("last_claim").or_else(|| obj.get("last-claim"))),
            stake_time: parse_kadena_time(obj.get("stake_time").or_else(|| obj.get("stake-time"))),
            claimed: parse_kadena_number(obj.get("claimed")),
        })
    }

    /// Seconds remaining until the next 6-hour claim cycle, or `0` if claimable now.
    pub fn seconds_until_next_claim(&self, now_unix_secs: i64) -> i64 {
        let Some(ref last) = self.last_claim else {
            return 0;
        };
        let Ok(dt) = chrono::DateTime::parse_from_rfc3339(last) else {
            return 0;
        };
        let next_claim = dt.timestamp() + CLAIM_COOLDOWN_SECONDS;
        (next_claim - now_unix_secs).max(0)
    }

    pub fn can_claim(&self, now_unix_secs: i64) -> bool {
        self.seconds_until_next_claim(now_unix_secs) == 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StakeStats {
    pub total_stakes: u64,
    pub total_staked_amount: f64,
}

impl StakeStats {
    pub fn from_pact_value(val: &Value) -> Result<Self> {
        let obj = val
            .as_object()
            .ok_or_else(|| anyhow!("expected object for stake stats"))?;
        Ok(Self {
            total_stakes: parse_kadena_number(
                obj.get("total-stakes").or_else(|| obj.get("total_stakes")),
            )
            .unwrap_or(0.0) as u64,
            total_staked_amount: parse_kadena_number(
                obj.get("total-staked-amount")
                    .or_else(|| obj.get("total_staked_amount")),
            )
            .unwrap_or(0.0),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PollTxStatus {
    Pending,
    Confirmed,
    Failed(String),
}

pub fn blake2b_256_bytes(msg: &[u8]) -> [u8; 32] {
    let mut hasher = Blake2bVar::new(32).expect("32-byte Blake2b output is valid");
    hasher.update(msg);
    let mut out = [0u8; 32];
    hasher
        .finalize_variable(&mut out)
        .expect("finalize 32-byte Blake2b");
    out
}

pub fn blake2b_256_b64url(msg: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(blake2b_256_bytes(msg))
}

/// Validate a string literal interpolated into Pact code so quotes/backslashes/newlines cannot break out.
pub fn validate_pact_string_arg(label: &str, value: &str) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        bail!("{label} cannot be empty");
    }
    if trimmed.len() > 512 {
        bail!("{label} exceeds maximum length");
    }
    if trimmed
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        bail!("{label} contains disallowed characters");
    }
    Ok(())
}

/// Format a positive floating-point CFLY amount as a valid Pact decimal literal (always contains `.`).
pub fn format_pact_decimal(amount: f64) -> Result<String> {
    if !amount.is_finite() || amount <= 0.0 {
        bail!("amount must be a finite positive number");
    }
    let formatted = format!("{amount:.8}");
    let trimmed = formatted.trim_end_matches('0');
    if trimmed.ends_with('.') {
        Ok(format!("{trimmed}0"))
    } else {
        Ok(trimmed.to_owned())
    }
}

pub fn build_local_request(
    config: &KadenaConfig,
    pact_code: &str,
    gas_limit: u64,
) -> Result<PreparedCommand> {
    let now = Utc::now();
    let payload = json!({
        "networkId": config.network_id,
        "payload": {
            "exec": {
                "data": {},
                "code": pact_code,
            }
        },
        "signers": [],
        "meta": {
            "chainId": config.chain_id,
            "sender": "",
            "gasLimit": gas_limit,
            "gasPrice": 0.0000001,
            "ttl": 600,
            "creationTime": now.timestamp(),
        },
        "nonce": now.to_rfc3339(),
    });
    let cmd_str = payload.to_string();
    let hash = blake2b_256_b64url(cmd_str.as_bytes());
    let body = json!({
        "cmd": cmd_str,
        "hash": hash,
        "sigs": [],
    })
    .to_string();

    Ok(PreparedCommand {
        url: config.local_url(),
        body,
        request_key: hash,
    })
}

pub fn build_signed_send_request(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    pact_code: &str,
    env_data: Value,
    capabilities: Vec<PactCapability>,
    gas_limit: u64,
) -> Result<PreparedCommand> {
    let secret_bytes = hex::decode(&wallet.secret_key)
        .map_err(|e| anyhow!("invalid wallet secret key hex: {e}"))?;
    let secret_arr: [u8; 32] = secret_bytes
        .try_into()
        .map_err(|_| anyhow!("wallet secret key must be 32 bytes"))?;
    let signing_key = SigningKey::from_bytes(&secret_arr);

    let now = Utc::now();
    let clist: Vec<Value> = capabilities
        .into_iter()
        .map(|c| json!({ "name": c.name, "args": c.args }))
        .collect();

    let payload = json!({
        "networkId": config.network_id,
        "payload": {
            "exec": {
                "data": env_data,
                "code": pact_code,
            }
        },
        "signers": [{
            "pubKey": wallet.public_key,
            "clist": clist,
        }],
        "meta": {
            "chainId": config.chain_id,
            "sender": GAS_STATION_SENDER,
            "gasLimit": gas_limit,
            "gasPrice": 0.0000001,
            "ttl": 600,
            "creationTime": now.timestamp(),
        },
        "nonce": now.to_rfc3339(),
    });

    let cmd_str = payload.to_string();
    let hash_bytes = blake2b_256_bytes(cmd_str.as_bytes());
    let hash_b64 = URL_SAFE_NO_PAD.encode(hash_bytes);
    let sig_hex = hex::encode(signing_key.sign(&hash_bytes).to_bytes());

    let body = json!({
        "cmds": [{
            "hash": hash_b64,
            "sigs": [{ "sig": sig_hex }],
            "cmd": cmd_str,
        }]
    })
    .to_string();

    Ok(PreparedCommand {
        url: config.send_url(),
        body,
        request_key: hash_b64,
    })
}

pub fn build_poll_request(config: &KadenaConfig, request_key: &str) -> PreparedCommand {
    PreparedCommand {
        url: config.poll_url(),
        body: json!({ "requestKeys": [request_key] }).to_string(),
        request_key: request_key.to_owned(),
    }
}

pub fn gas_payer_cap(config: &KadenaConfig) -> PactCapability {
    PactCapability {
        name: format!("{}.GAS_PAYER", config.gas_station),
        args: vec![json!(GAS_STATION_SENDER), json!({"int": 1}), json!(1.0)],
    }
}

pub fn build_get_kda_balance_cmd(config: &KadenaConfig, account: &str) -> Result<PreparedCommand> {
    build_token_balance_cmd(config, "coin", account)
}

pub fn build_get_cfly_balance_cmd(config: &KadenaConfig, account: &str) -> Result<PreparedCommand> {
    build_token_balance_cmd(config, &config.token_module, account)
}

fn build_token_balance_cmd(
    config: &KadenaConfig,
    module_name: &str,
    account: &str,
) -> Result<PreparedCommand> {
    validate_kadena_account(account)?;
    let code = format!(r#"({module_name}.get-balance "{}")"#, account.trim());
    build_local_request(config, &code, 150_000)
}

pub fn build_get_node_info_cmd(config: &KadenaConfig, peer_id: &str) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    let code = format!(r#"({}.get-node "{}")"#, config.contract_module, peer_id.trim());
    build_local_request(config, &code, 150_000)
}

pub fn build_get_node_stake_cmd(config: &KadenaConfig, peer_id: &str) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    let code = format!(
        r#"({}.get-node-stake "{}")"#,
        config.contract_module,
        peer_id.trim()
    );
    build_local_request(config, &code, 150_000)
}

pub fn build_calculate_rewards_cmd(config: &KadenaConfig, peer_id: &str) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    let code = format!(
        r#"({}.calculate-days-and-reward "{}")"#,
        config.contract_module,
        peer_id.trim()
    );
    build_local_request(config, &code, 150_000)
}

pub fn build_get_apy_cmd(config: &KadenaConfig) -> Result<PreparedCommand> {
    let code = format!(r#"({}.calculate-apy)"#, config.contract_module);
    build_local_request(config, &code, 150_000)
}

pub fn build_get_stake_stats_cmd(config: &KadenaConfig) -> Result<PreparedCommand> {
    let code = format!(r#"({}.get-stakes-stats)"#, config.contract_module);
    build_local_request(config, &code, 150_000)
}

pub fn build_get_account_nodes_cmd(config: &KadenaConfig, account: &str) -> Result<PreparedCommand> {
    validate_kadena_account(account)?;
    let code = format!(
        r#"({}.get-account-nodes "{}")"#,
        config.contract_module,
        account.trim()
    );
    build_local_request(config, &code, 150_000)
}

pub fn build_get_all_active_nodes_cmd(config: &KadenaConfig) -> Result<PreparedCommand> {
    let code = format!(r#"({}.get-all-active-nodes)"#, config.contract_module);
    build_local_request(config, &code, 150_000)
}

pub fn build_create_node_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    peer_id: &str,
    multiaddr: &str,
) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    validate_pact_string_arg("multiaddr", multiaddr)?;
    validate_kadena_account(&wallet.account)?;

    let code = format!(
        r#"({}.new-node "{}" "active" "{}" "{}" (read-keyset "ks"))"#,
        config.contract_module,
        peer_id.trim(),
        multiaddr.trim(),
        wallet.account
    );
    let env_data = json!({
        "ks": {
            "pred": "keys-all",
            "keys": [wallet.public_key]
        }
    });
    let caps = vec![
        gas_payer_cap(config),
        PactCapability {
            name: format!("{}.NEW_NODE", config.contract_module),
            args: vec![],
        },
    ];
    build_signed_send_request(config, wallet, &code, env_data, caps, 2_000)
}

pub fn build_activate_node_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    peer_id: &str,
    multiaddr: &str,
) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    validate_pact_string_arg("multiaddr", multiaddr)?;

    let code = format!(
        r#"({}.update-node "{}" "{}" "active")"#,
        config.contract_module,
        peer_id.trim(),
        multiaddr.trim()
    );
    let caps = vec![
        gas_payer_cap(config),
        PactCapability {
            name: format!("{}.NODE_GUARD", config.contract_module),
            args: vec![json!(peer_id.trim())],
        },
    ];
    build_signed_send_request(config, wallet, &code, json!({}), caps, 2_000)
}

pub fn build_claim_reward_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    peer_id: &str,
) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    validate_kadena_account(&wallet.account)?;

    let code = format!(
        r#"({}.claim-reward "{}" "{}")"#,
        config.contract_module,
        wallet.account,
        peer_id.trim()
    );
    let caps = vec![
        gas_payer_cap(config),
        PactCapability {
            name: format!("{}.NODE_GUARD", config.contract_module),
            args: vec![json!(peer_id.trim())],
        },
    ];
    build_signed_send_request(config, wallet, &code, json!({}), caps, 2_000)
}

pub fn build_stake_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    peer_id: &str,
) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    validate_kadena_account(&wallet.account)?;

    let code = format!(
        r#"({}.stake "{}" "{}")"#,
        config.contract_module,
        wallet.account,
        peer_id.trim()
    );
    let caps = vec![
        gas_payer_cap(config),
        PactCapability {
            name: format!("{}.ACCOUNT_AUTH", config.contract_module),
            args: vec![json!(wallet.account)],
        },
        PactCapability {
            name: format!("{}.NODE_GUARD", config.contract_module),
            args: vec![json!(peer_id.trim())],
        },
        PactCapability {
            name: format!("{}.TRANSFER", config.token_module),
            args: vec![
                json!(wallet.account),
                json!(STAKING_BANK_ACCOUNT),
                json!(MIN_STAKE_CFLY),
            ],
        },
    ];
    build_signed_send_request(config, wallet, &code, json!({}), caps, 2_000)
}

pub fn build_unstake_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    peer_id: &str,
) -> Result<PreparedCommand> {
    validate_pact_string_arg("peerId", peer_id)?;
    validate_kadena_account(&wallet.account)?;

    let code = format!(
        r#"({}.unstake "{}" "{}")"#,
        config.contract_module,
        wallet.account,
        peer_id.trim()
    );
    let caps = vec![
        gas_payer_cap(config),
        PactCapability {
            name: format!("{}.ACCOUNT_AUTH", config.contract_module),
            args: vec![json!(wallet.account)],
        },
    ];
    build_signed_send_request(config, wallet, &code, json!({}), caps, 2_000)
}

pub fn build_transfer_kda_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    to_account: &str,
    amount: f64,
) -> Result<PreparedCommand> {
    build_token_transfer_tx(config, "coin", wallet, to_account, amount, false)
}

pub fn build_transfer_cfly_tx(
    config: &KadenaConfig,
    wallet: &WalletInfo,
    to_account: &str,
    amount: f64,
) -> Result<PreparedCommand> {
    build_token_transfer_tx(
        config,
        &config.token_module,
        wallet,
        to_account,
        amount,
        true,
    )
}

fn build_token_transfer_tx(
    config: &KadenaConfig,
    module_name: &str,
    wallet: &WalletInfo,
    to_account: &str,
    amount: f64,
    use_gas_station: bool,
) -> Result<PreparedCommand> {
    validate_kadena_account(&wallet.account)?;
    validate_kadena_account(to_account)?;
    let amount_lit = format_pact_decimal(amount)?;

    let code = format!(
        r#"({module_name}.transfer "{}" "{}" {amount_lit})"#,
        wallet.account,
        to_account.trim()
    );
    let mut caps = Vec::new();
    if use_gas_station {
        caps.push(gas_payer_cap(config));
    } else {
        caps.push(PactCapability {
            name: "coin.GAS".to_owned(),
            args: vec![],
        });
    }
    caps.push(PactCapability {
        name: format!("{module_name}.TRANSFER"),
        args: vec![
            json!(wallet.account),
            json!(to_account.trim()),
            json!(amount),
        ],
    });
    build_signed_send_request(config, wallet, &code, json!({}), caps, 2_000)
}

pub fn extract_local_success_data(body: &str) -> Result<Value> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|e| anyhow!("invalid Pact local response JSON: {e}"))?;
    let result = parsed
        .get("result")
        .ok_or_else(|| anyhow!("missing 'result' in Pact response"))?;
    let status = result
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if status == "success" {
        Ok(result.get("data").cloned().unwrap_or(Value::Null))
    } else {
        let msg = result
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Pact execution failed");
        bail!("{msg}")
    }
}

pub fn extract_send_request_key(body: &str) -> Result<String> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|e| anyhow!("invalid Pact send response JSON: {e}"))?;
    parsed
        .get("requestKeys")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("missing requestKeys in Chainweb response: {body}"))
}

pub fn parse_poll_status(body: &str, request_key: &str) -> Result<PollTxStatus> {
    let parsed: Value =
        serde_json::from_str(body).map_err(|e| anyhow!("invalid Pact poll response JSON: {e}"))?;
    let Some(tx) = parsed.get(request_key) else {
        return Ok(PollTxStatus::Pending);
    };
    let result = tx.get("result").unwrap_or(&Value::Null);
    match result.get("status").and_then(Value::as_str) {
        Some("success") => Ok(PollTxStatus::Confirmed),
        Some("failure") => {
            let msg = result
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Transaction failed on Chainweb");
            Ok(PollTxStatus::Failed(msg.to_owned()))
        }
        _ => Ok(PollTxStatus::Pending),
    }
}

pub fn parse_kadena_number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    if let Some(n) = value.as_i64() {
        return Some(n as f64);
    }
    if let Some(s) = value.as_str() {
        return s.parse::<f64>().ok();
    }
    if let Some(obj) = value.as_object() {
        if let Some(dec) = obj.get("decimal") {
            return parse_kadena_number(Some(dec));
        }
        if let Some(int_v) = obj.get("int") {
            return parse_kadena_number(Some(int_v));
        }
    }
    None
}

pub fn parse_kadena_time(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if let Some(s) = value.as_str() {
        return Some(s.to_owned());
    }
    if let Some(obj) = value.as_object() {
        return obj
            .get("timep")
            .or_else(|| obj.get("time"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::derive_wallet_from_mnemonic;

    #[test]
    fn parses_kadena_numeric_and_time_wrappers() {
        assert_eq!(parse_kadena_number(Some(&json!({"decimal": "123.45"}))), Some(123.45));
        assert_eq!(parse_kadena_number(Some(&json!({"int": 50000}))), Some(50000.0));
        assert_eq!(
            parse_kadena_time(Some(&json!({"timep": "2026-01-01T00:00:00Z"}))),
            Some("2026-01-01T00:00:00Z".to_owned())
        );
    }

    #[test]
    fn pact_injection_is_rejected() {
        let cfg = KadenaConfig::default();
        assert!(build_get_node_info_cmd(&cfg, r#"abc") (coin.transfer "a" "b" 1.0)"#).is_err());
        assert!(build_get_cfly_balance_cmd(&cfg, r#"k:deadbeef" )"#).is_err());
    }

    #[test]
    fn formats_decimal_literals_with_dot() {
        assert_eq!(format_pact_decimal(50.0).unwrap(), "50.0");
        assert_eq!(format_pact_decimal(12.345).unwrap(), "12.345");
        assert!(format_pact_decimal(0.0).is_err());
        assert!(format_pact_decimal(-5.0).is_err());
    }

    #[test]
    fn builds_valid_signed_transfer_command() {
        let cfg = KadenaConfig::default();
        let wallet = derive_wallet_from_mnemonic(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let dest = format!("k:{}", "a".repeat(64));
        let cmd = build_transfer_cfly_tx(&cfg, &wallet, &dest, 25.0).unwrap();
        assert!(cmd.url.ends_with("/api/v1/send"));
        let parsed: Value = serde_json::from_str(&cmd.body).unwrap();
        let first = &parsed["cmds"][0];
        assert_eq!(first["hash"].as_str().unwrap(), cmd.request_key);
        assert_eq!(first["sigs"][0]["sig"].as_str().unwrap().len(), 128);
        assert!(first["cmd"].as_str().unwrap().contains("25.0)"));
    }
}
