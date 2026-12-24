//! Active-site federated external Assets authority allowlist state on [`SharedState`] (s-1116).
//!
//! Guarantees:
//! - Empty by default; populated only from the currently connected site's authenticated
//!   `GET /api/v1/federation/asset-authorities`.
//! - Cleared immediately on operator endpoint switch, logout, or auth expiration so a prior
//!   site's external authority allowlist can never leak into a new connection.
//!
//! Non-guarantees:
//! - Persisting external authority allowlists across process restarts.

use super::state::SharedState;

impl SharedState {
    /// Snapshot of operator-approved external Assets authorities for the active site (s-1116).
    pub fn get_federated_asset_authorities(
        &self,
    ) -> Vec<crate::api::federation::AllowedAssetAuthority> {
        self.federated_asset_authorities
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Replace the active site's approved external Assets authorities (s-1116).
    pub fn set_federated_asset_authorities(
        &self,
        authorities: Vec<crate::api::federation::AllowedAssetAuthority>,
    ) {
        *self
            .federated_asset_authorities
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = authorities;
    }

    /// Immediately clear approved external Assets authorities (endpoint switch / logout · s-1116).
    pub fn clear_federated_asset_authorities(&self) {
        self.federated_asset_authorities
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EnvRestoreGuard {
        saved: Vec<(&'static str, Option<String>)>,
    }

    impl EnvRestoreGuard {
        fn capture() -> Self {
            const KEYS: &[&str] = &["AUTH_URL", "WORLD_URL", "ASSETS_URL", "ZENOH_CONNECT"];
            let saved = KEYS.iter().map(|&k| (k, std::env::var(k).ok())).collect();
            Self { saved }
        }
    }

    impl Drop for EnvRestoreGuard {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    #[test]
    fn s1116_apply_endpoints_clears_stale_federated_asset_authorities() {
        let _env_lock = crate::prefs::operator::prefs_env_lock_for_tests();
        let _env_restore = EnvRestoreGuard::capture();

        let shared = SharedState::new_for_test();
        shared.set_federated_asset_authorities(vec![
            crate::api::federation::AllowedAssetAuthority {
                authority: "assets.mori.example".into(),
                scheme: "https".into(),
                operator_id: Some("22222222-2222-4222-8222-222222222222".into()),
            },
        ]);
        assert_eq!(shared.get_federated_asset_authorities().len(), 1);

        // Switching operator endpoints must immediately drop the previous site's allowlist.
        let ep_next = crate::prefs::operator::Endpoints {
            auth_url: "https://auth.site-b.example".into(),
            world_url: "https://world.site-b.example".into(),
            assets_url: "https://assets.site-b.example".into(),
            zenoh_connect: "tls/relay.site-b.example:7447".into(),
        };
        shared.apply_endpoints(&ep_next);
        assert!(
            shared.get_federated_asset_authorities().is_empty(),
            "stale external asset authorities must be cleared on endpoint switch"
        );

        let uri = "alch://assets.mori.example/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
        assert!(
            crate::api::assets_fetch::resolve_asset_uri_target(
                uri,
                &shared.get_assets_url(),
                &shared.get_federated_asset_authorities(),
            )
            .is_err(),
            "former site's external authority must fail closed after endpoint switch"
        );
    }
}
