use tetra_config::bluestation_bs::SharedConfig;

/// Returns true if the Brew component is active
#[inline]
pub fn is_active(config: &SharedConfig) -> bool {
    config.config().brew.is_some()
}

/// Returns true if the SDS over Brew feature is enabled
#[inline]
pub fn feature_sds_enabled(config: &SharedConfig) -> bool {
    config.config().brew.as_ref().is_some_and(|brew| brew.feature_sds_enabled)
}

/// Determine if a given GSSI should be routed over Brew, or is restricted to local handling
pub fn is_brew_gssi_routable(config: &SharedConfig, ssi: u32) -> bool {
    let Some(brew_config) = &config.config().brew else {
        // Brew not configured, so no routing to Brew
        return false;
    };
    if config.config().cell.local_ssi_ranges.contains(ssi) {
        // Range overridden as local
        return false;
    }

    // Check if whitelist is present and if so, check
    if let Some(whitelist) = &brew_config.whitelisted_ssis {
        if whitelist.contains(&ssi) {
            // Range explicitly whitelisted for routing to Brew
            return true;
        } else {
            // Not in whitelist - block routing to Brew
            return false;
        }
    }

    // No whitelist present, default to allow
    true
}

/// Determine if a given ISSI should be sent to the Brew server.
/// On TetraPack, ISSIs must be exactly 7 digits (1_000_000..=9_999_999). Other servers allow all ISSIs.
pub fn is_brew_issi_routable(config: &SharedConfig, issi: u32) -> bool {
    let cfg = config.config();
    let Some(brew_config) = &cfg.brew else {
        return false;
    };
    if brew_config.is_tetrapack() {
        (1_000_000..=9_999_999).contains(&issi)
    } else {
        true
    }
}
