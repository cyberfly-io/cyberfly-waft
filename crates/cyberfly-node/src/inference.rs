//! Opt-in AI inference policy evaluator and platform readiness checks for CyberFly Waft.
//!
//! - Mobile targets (`Android` / `iOS`): LiteRT-LM (`gemma-4-E2B-it-litert-lm`, `embeddinggemma-2-text-270m`)
//! - Desktop targets (`Windows` / `Linux` / `macOS`): Gemma 4 E4B (`gemma-4-e4b-it-qat`, `embeddinggemma-2`)
//!
//! Preserves wire compatibility with `DiscoveryNode` (`cyberfly-discovery-v2-postcard!!`)
//! and guarantees no AI worker capability is advertised unless opt-in, resource/thermal policies,
//! AND live runtime health checks pass.

use serde::{Deserialize, Serialize};

// Local execution evidence is process-local and cannot be supplied by a peer.
static EXECUTED: std::sync::Mutex<Vec<EdgeModelProfile>> = std::sync::Mutex::new(Vec::new());

fn record_execution(profile: EdgeModelProfile, successful: bool) {
    let mut profiles = EXECUTED.lock().unwrap_or_else(|p| p.into_inner());
    profiles.retain(|p| *p != profile);
    if successful { profiles.push(profile); }
}

/// Supported AI model profiles across mobile and desktop CyberFly Waft targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeModelProfile {
    /// Desktop GGUF instruction model (`gemma-4-e4b-it-qat`)
    Gemma4E4bItQat,
    /// Desktop Dense/Matryoshka embedding model (`embeddinggemma-2`)
    EmbeddingGemma2,
    /// Mobile LiteRT-LM instruction model (`gemma-4-E2B-it-litert-lm`)
    Gemma4E2bItLitertLm,
    /// Mobile on-device embedding model (`embeddinggemma-2-text-270m`)
    EmbeddingGemma2Text270m,
}

impl EdgeModelProfile {
    pub fn model_id(&self) -> &'static str {
        match self {
            Self::Gemma4E4bItQat => "gemma-4-e4b-it-qat",
            Self::EmbeddingGemma2 => "embeddinggemma-2",
            Self::Gemma4E2bItLitertLm => "gemma-4-E2B-it-litert-lm",
            Self::EmbeddingGemma2Text270m => "embeddinggemma-2-text-270m",
        }
    }

    pub fn runtime_name(&self) -> &'static str {
        match self {
            Self::Gemma4E4bItQat | Self::EmbeddingGemma2 => "llamacpp",
            Self::Gemma4E2bItLitertLm | Self::EmbeddingGemma2Text270m => "litert-lm",
        }
    }

    pub fn min_free_ram_mb(&self) -> u64 {
        match self {
            Self::Gemma4E4bItQat => 4608,
            Self::Gemma4E2bItLitertLm => 2560,
            Self::EmbeddingGemma2 => 1024,
            Self::EmbeddingGemma2Text270m => 768,
        }
    }

    pub fn is_mobile_profile(&self) -> bool {
        matches!(
            self,
            Self::Gemma4E2bItLitertLm | Self::EmbeddingGemma2Text270m
        )
    }

    /// Returns the default candidate profiles for the compiled target platform.
    pub fn platform_defaults() -> &'static [EdgeModelProfile] {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            &[
                EdgeModelProfile::Gemma4E2bItLitertLm,
                EdgeModelProfile::EmbeddingGemma2Text270m,
            ]
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            &[
                EdgeModelProfile::Gemma4E4bItQat,
                EdgeModelProfile::EmbeddingGemma2,
            ]
        }
    }
}

/// Device owner policy controlling opt-in edge/desktop AI execution in CyberFly Waft.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MobileAiPolicy {
    pub opt_in: bool,
    pub require_charging: bool,
    pub require_wifi_for_downloads: bool,
    pub min_battery_percent: u8,
    pub max_thermal_status: u8,
    pub max_concurrent_jobs: u8,
}

impl Default for MobileAiPolicy {
    fn default() -> Self {
        Self {
            opt_in: false,
            require_charging: cfg!(any(target_os = "android", target_os = "ios")),
            require_wifi_for_downloads: true,
            min_battery_percent: 30,
            // Mobile thermal threshold: block severe/critical throttling (>= 3)
            max_thermal_status: 2,
            max_concurrent_jobs: 1,
        }
    }
}

/// Live device telemetry evaluated prior to advertising or accepting inference tasks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EdgeTelemetrySnapshot {
    pub is_charging: bool,
    pub battery_percent: u8,
    pub is_unmetered_wifi: bool,
    pub thermal_status: u8,
    pub available_ram_mb: u64,
    pub engine_healthy: bool,
    pub verified_models: Vec<String>,
}

/// Separate capability advertisement metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeCapabilityAdvertisement {
    pub edge_ai_ready: bool,
    pub runtime: String,
    pub models: Vec<String>,
    pub max_concurrent_jobs: u8,
}

/// Fail-closed readiness check against device policy and AI runtime state.
pub fn evaluate_edge_readiness(
    policy: &MobileAiPolicy,
    telemetry: &EdgeTelemetrySnapshot,
    required_model: EdgeModelProfile,
) -> Result<(), &'static str> {
    if !policy.opt_in {
        return Err("ai_worker_not_opted_in");
    }
    if policy.max_concurrent_jobs == 0 {
        return Err("no_worker_slots");
    }
    if policy.require_charging && !telemetry.is_charging {
        return Err("charger_required");
    }
    if telemetry.battery_percent < policy.min_battery_percent {
        return Err("battery_below_threshold");
    }
    if telemetry.thermal_status > policy.max_thermal_status {
        return Err("thermal_throttled");
    }
    if telemetry.available_ram_mb < required_model.min_free_ram_mb() {
        return Err("insufficient_free_ram");
    }
    if !telemetry.engine_healthy {
        return Err("ai_engine_unhealthy");
    }
    if !telemetry
        .verified_models
        .iter()
        .any(|m| m == required_model.model_id())
    {
        return Err("verified_model_not_installed");
    }
    if !EXECUTED.lock().unwrap_or_else(|p| p.into_inner()).contains(&required_model) {
        return Err("model_execution_unverified");
    }
    Ok(())
}

/// Gate large weight downloads over metered connections.
pub fn allow_model_download(policy: &MobileAiPolicy, telemetry: &EdgeTelemetrySnapshot) -> bool {
    if !policy.opt_in {
        return false;
    }
    if policy.require_wifi_for_downloads && !telemetry.is_unmetered_wifi {
        return false;
    }
    true
}

/// Evaluate and construct capability advertisements for explicit candidate profiles.
pub fn build_advertisement_for_profiles(
    policy: &MobileAiPolicy,
    telemetry: &EdgeTelemetrySnapshot,
    profiles: &[EdgeModelProfile],
) -> Option<EdgeCapabilityAdvertisement> {
    let ready_profiles: Vec<EdgeModelProfile> = profiles
        .iter()
        .copied()
        .filter(|p| evaluate_edge_readiness(policy, telemetry, *p).is_ok())
        .collect();

    let first = ready_profiles.first()?;
    Some(EdgeCapabilityAdvertisement {
        edge_ai_ready: true,
        runtime: first.runtime_name().to_string(),
        models: ready_profiles
            .iter()
            .map(|p| p.model_id().to_string())
            .collect(),
        max_concurrent_jobs: policy.max_concurrent_jobs,
    })
}

/// Construct capability advertisement strictly for verified, platform-appropriate profiles.
pub fn build_edge_advertisement(
    policy: &MobileAiPolicy,
    telemetry: &EdgeTelemetrySnapshot,
) -> Option<EdgeCapabilityAdvertisement> {
    build_advertisement_for_profiles(policy, telemetry, EdgeModelProfile::platform_defaults())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy_desktop_snapshot() -> EdgeTelemetrySnapshot {
        EdgeTelemetrySnapshot {
            is_charging: true,
            battery_percent: 100,
            is_unmetered_wifi: true,
            thermal_status: 0,
            available_ram_mb: 8192,
            engine_healthy: true,
            verified_models: vec![
                "gemma-4-e4b-it-qat".to_string(),
                "embeddinggemma-2".to_string(),
                "gemma-4-E2B-it-litert-lm".to_string(),
                "embeddinggemma-2-text-270m".to_string(),
            ],
        }
    }

    #[test]
    fn disabled_by_default_blocks_advertisement() {
        let policy = MobileAiPolicy::default();
        let snap = healthy_desktop_snapshot();
        assert!(build_edge_advertisement(&policy, &snap).is_none());
        assert!(!allow_model_download(&policy, &snap));
    }

    #[test]
    fn desktop_defaults_advertise_gemma4_e4b() {
        let policy = MobileAiPolicy {
            opt_in: true,
            require_charging: false,
            ..Default::default()
        };
        let snap = healthy_desktop_snapshot();
        record_execution(EdgeModelProfile::Gemma4E4bItQat, true);
        record_execution(EdgeModelProfile::EmbeddingGemma2, true);
        let adv = build_advertisement_for_profiles(
            &policy,
            &snap,
            &[
                EdgeModelProfile::Gemma4E4bItQat,
                EdgeModelProfile::EmbeddingGemma2,
            ],
        )
        .expect("desktop E4B profile ready");
        assert_eq!(adv.runtime, "llamacpp");
        assert_eq!(adv.models, vec!["gemma-4-e4b-it-qat", "embeddinggemma-2"]);
    }

    #[test]
    fn mobile_profile_gates_low_ram_and_battery() {
        let policy = MobileAiPolicy {
            opt_in: true,
            require_charging: true,
            ..Default::default()
        };
        let mut snap = healthy_desktop_snapshot();
        record_execution(EdgeModelProfile::EmbeddingGemma2Text270m, false);
        assert_eq!(evaluate_edge_readiness(&policy, &snap, EdgeModelProfile::EmbeddingGemma2Text270m),
                   Err("model_execution_unverified"));
        record_execution(EdgeModelProfile::EmbeddingGemma2Text270m, true);
        snap.available_ram_mb = 1024;
        let adv = build_advertisement_for_profiles(
            &policy,
            &snap,
            &[
                EdgeModelProfile::Gemma4E2bItLitertLm,
                EdgeModelProfile::EmbeddingGemma2Text270m,
            ],
        )
        .expect("small embedding fits in 1024 MB");
        assert_eq!(adv.runtime, "litert-lm");
        assert_eq!(adv.models, vec!["embeddinggemma-2-text-270m"]);

        snap.is_charging = false;
        assert!(
            build_advertisement_for_profiles(
                &policy,
                &snap,
                &[EdgeModelProfile::EmbeddingGemma2Text270m],
            )
            .is_none()
        );
    }
}

#[derive(Debug)]
pub enum LocalOutput {
    Text(String),
    Embedding(Vec<f32>),
}

impl LocalOutput {
    fn embedding(values: Vec<f32>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !values.is_empty()
                && values.iter().all(|v| v.is_finite())
                && values.iter().any(|v| *v != 0.0),
            "The model returned an invalid embedding"
        );
        Ok(Self::Embedding(values))
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub mod desktop;

#[cfg(feature = "litert-lm")]
pub mod litert;
