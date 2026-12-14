//! [`StackConfig`], the parsed configuration with the checks that span sections, and
//! [`SharedConfig`], the validated configuration shared read-only across the stack.

use serde::Deserialize;
use std::sync::Arc;
use tetra_core::{SecurityClass, freqs::FreqInfo};
use tetra_crypto::components::aie;
use tetra_netcom::protocols::netcom::NetcomServiceUsage;

use crate::bluestation_bs::{
    AieApprovalBinding, CfgCellInfo, CfgNetInfo, CfgNetcom, CfgPhyIo, CfgSecurity, PhyBackend, aie_alg_list, validate_node_id,
};

use super::sec_brew::CfgBrew;

/// Role of the stack. `Ms` is used by the MS-side entities; no binary runs an MS stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum StackMode {
    Bs,
    Ms,
    Mon,
}

/// Configuration of a stack, read by [`parsing`](super::parsing).
#[derive(Debug, Clone)]
pub struct StackConfig {
    pub stack_mode: StackMode,
    pub debug_log: Option<String>,
    /// Names this base station, e.g. "bs01"; part of its AIE approval
    pub node_id: Option<String>,

    pub phy_io: CfgPhyIo,
    pub net: CfgNetInfo,
    pub cell: CfgCellInfo,
    pub security: CfgSecurity,

    /// Brew protocol (TetraPack/BrandMeister) configuration
    pub brew: Option<CfgBrew>,

    /// Netcom endpoint configuration (zero or more endpoints).
    pub netcom: Vec<CfgNetcom>,
}

/// Whether the configured `aie_approval` approves air interface encryption for this config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AieApprovalState {
    Approved,
    /// No `aie_approval`
    Missing,
    /// An `aie_approval`, but no `node_id` it could apply to
    NoNodeId,
    /// An `aie_approval` for other settings or another notice version, so revoked
    Mismatch,
}

impl StackConfig {
    /// What an AIE approval of this config applies to, if it has a node ID.
    pub fn aie_approval_binding(&self) -> Option<AieApprovalBinding> {
        Some(AieApprovalBinding {
            node_id: self.node_id.clone()?,
            mcc: self.net.mcc,
            mnc: self.net.mnc,
            algs: self.security.aie_enabled_algs.clone(),
        })
    }

    pub fn aie_approval_state(&self) -> AieApprovalState {
        let Some(approval) = &self.security.aie_approval else {
            return AieApprovalState::Missing;
        };
        match self.aie_approval_binding() {
            None => AieApprovalState::NoNodeId,
            Some(binding) if binding.approval() == *approval => AieApprovalState::Approved,
            Some(_) => AieApprovalState::Mismatch,
        }
    }

    /// One line describing the security configuration, logged at startup.
    /// A `[[netcom]]` endpoint is configured as the subscriber service
    pub fn uses_subscriber_service(&self) -> bool {
        self.netcom.iter().any(|n| n.usage.contains(&NetcomServiceUsage::SubscriberService))
    }

    pub fn security_summary(&self) -> String {
        if self.security.security_class == SecurityClass::Class3 {
            let node_id = self.node_id.as_deref().unwrap_or("?");
            return format!(
                "Security: class 3, AIE enabled with {} (approved for node {}, MCC {}, MNC {})",
                aie_alg_list(&self.security.aie_enabled_algs),
                node_id,
                self.net.mcc,
                self.net.mnc
            );
        }
        let class = match self.security.security_class {
            SecurityClass::Class2 => 2,
            _ => 1,
        };
        let note = match self.aie_approval_state() {
            AieApprovalState::Missing => "",
            AieApprovalState::Approved => " (approved, but unused outside class 3)",
            AieApprovalState::NoNodeId => " (aie_approval present, but node_id is not set)",
            AieApprovalState::Mismatch => " (aie_approval does not match this config and is revoked)",
        };
        format!("Security: class {class}, AIE disabled{note}")
    }

    /// Validate that all required configuration fields are properly set.
    pub fn validate(&self) -> Result<(), String> {
        if self.brew.as_ref().is_some_and(|brew| brew.ca_cert.is_some() && !brew.tls) {
            return Err("brew: ca_cert requires tls = true".to_string());
        }
        if let Some(node_id) = &self.node_id {
            validate_node_id(node_id)?;
        }
        if self.security.security_class == SecurityClass::Class3 && self.brew.as_ref().is_some_and(CfgBrew::is_tetrapack) {
            return Err(
                "security.security_class = 3 cannot be combined with brew.host = core.tetrapack.online. \
                 Remove [brew], use a different Brew endpoint, or select security_class = 1."
                    .to_string(),
            );
        }

        if self.security.security_class == SecurityClass::Class3 {
            if !self.uses_subscriber_service() {
                return Err(
                    "security.security_class = 3 needs a subscriber service, for authentication and the CCK: \
                     add a [[netcom]] endpoint with usage = [\"SubscriberService\"]"
                        .to_string(),
                );
            }
            if self.security.aie_enabled_algs.is_empty() {
                return Err("security.security_class = 3 needs at least one algorithm in security.aie_enabled_algs".to_string());
            }
            let missing: Vec<_> = self
                .security
                .aie_enabled_algs
                .iter()
                .copied()
                .filter(|alg| !aie::is_compiled(*alg))
                .collect();
            if !missing.is_empty() {
                return Err(format!(
                    "security.aie_enabled_algs selects {}, which this build does not include",
                    aie_alg_list(&missing)
                ));
            }
            let problem = match self.aie_approval_state() {
                AieApprovalState::Approved => None,
                AieApprovalState::Missing => Some("requires approval of air interface encryption"),
                AieApprovalState::NoNodeId => Some("requires node_id, which the approval applies to"),
                AieApprovalState::Mismatch => Some(
                    "requires approval of air interface encryption, but security.aie_approval does not match: \
                     changing node_id, net_info.mcc, net_info.mnc or security.aie_enabled_algs revokes it",
                ),
            };
            if let Some(problem) = problem {
                return Err(format!(
                    "security.security_class = 3 {problem}. Run `bluestation-bs --approve-aie <config>` \
                     (or `infra_helper approve-aie <node>`) to approve it."
                ));
            }
        }

        // Check input device settings
        match self.phy_io.backend {
            PhyBackend::SoapySdr => {
                if self.phy_io.soapysdr.is_none() {
                    return Err("soapysdr configuration must be provided for Soapysdr backend".to_string());
                };
            }
            PhyBackend::None => {} // For testing
        };

        // Monitors tune explicit DL/UL frequencies and do not generate SYSINFO. Its carrier
        // description is therefore not required (and may be the very thing being investigated).
        if self.phy_io.backend == PhyBackend::SoapySdr && self.stack_mode != StackMode::Mon {
            let soapy_cfg = self
                .phy_io
                .soapysdr
                .as_ref()
                .expect("SoapySdr config must be set for SoapySdr PhyIo");

            let freq_info = match FreqInfo::from_components(
                self.cell.freq_band,
                self.cell.main_carrier,
                self.cell.freq_offset_hz,
                self.cell.reverse_operation,
                self.cell.duplex_spacing_id,
                self.cell.custom_duplex_spacing,
            ) {
                Ok(f) => f,
                Err(e) => {
                    return Err(format!("Invalid cell info frequency settings: {}", e));
                }
            };

            let (dlfreq, ulfreq) = freq_info.get_freqs();

            println!("    {:?}", freq_info);
            println!("    Derived DL freq: {} Hz, UL freq: {} Hz\n", dlfreq, ulfreq);

            if soapy_cfg.dl_freq as u32 != dlfreq {
                return Err("PhyIo DlFrequency does not match computed FreqInfo".to_string());
            };
            if soapy_cfg.ul_freq as u32 != ulfreq {
                return Err("PhyIo UlFrequency does not match computed FreqInfo".to_string());
            };
        }

        if self.cell.ms_txpwr_max_cell > 7 {
            return Err("ms_txpwr_max_cell must be 0-7 (3 bits)".to_string());
        }

        // Validate timezone if configured
        if let Some(ref tz) = self.cell.timezone {
            if tz.parse::<chrono_tz::Tz>().is_err() {
                return Err("Invalid IANA timezone name in cell.timezone".to_string());
            }
        }

        Ok(())
    }
}

/// A validated [`StackConfig`], shared read-only. Clones share the same config.
#[derive(Clone)]
pub struct SharedConfig {
    /// Read-only configuration (immutable after construction).
    cfg: Arc<StackConfig>,
}

impl SharedConfig {
    pub fn from_parts(cfg: StackConfig) -> Self {
        Self::try_from_parts(cfg).unwrap_or_else(|e| panic!("Invalid stack configuration: {}", e))
    }

    /// Validate configuration and return errors without panicking.
    pub fn try_from_parts(cfg: StackConfig) -> Result<Self, String> {
        cfg.validate()?;
        Ok(Self { cfg: Arc::new(cfg) })
    }

    /// Access immutable config.
    pub fn config(&self) -> Arc<StackConfig> {
        Arc::clone(&self.cfg)
    }
}
