// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The issuer's readiness checks (ADR 0023, section 1), served on the
//! management port by `portitor_runtime::health`. Only its own
//! dependencies, never a holder:
//!
//! - `database`: the database answers (PostgreSQL, or the `SQLite`
//!   file);
//! - `key`: the issuer's key is loaded and signs (with a key store: the
//!   store answers);
//! - `status-lists`: both status lists it serves (`vc11`, `vc20`) are in
//!   the store and signed by a key the DID document lists: the key that
//!   signs now, or one that signed before (another replica may still run
//!   with it during a key rotation, and a list signed by an older key
//!   version is signed again within a minute, `status_lists::refresh`).

use std::sync::Arc;

use portitor_dcp::Jwk;
use portitor_runtime::BoxFuture;
use portitor_runtime::database::{Database, DatabaseSetting};
use portitor_runtime::health::{
    Check, HealthChecks, blocking, database_answers, key_signs, signed_by,
};

use crate::Issuer;
use crate::status_lists;

/// The issuer's checks, for `issuer` with its `database`, opened from
/// `setting`.
#[must_use]
pub fn readiness_checks(
    issuer: &Arc<Issuer>,
    setting: DatabaseSetting,
    database: Arc<Database>,
) -> HealthChecks {
    let mut checks = HealthChecks::new();
    checks.add(
        "database",
        blocking(move || database_answers(&setting, &database)),
    );
    checks.add("key", key_signs(Arc::clone(&issuer.signer)));
    checks.add("status-lists", Arc::new(ListsServed(Arc::clone(issuer))));
    checks
}

/// Check: both status lists of the issuer are in the store and signed
/// by a key its DID document lists ([`lists_signed_by`]). The lists are
/// signed at start (the issuer does not start otherwise) and a new one
/// replaces the old only when built from as many revocations or more,
/// so this fails only when the store or the key store does, or another
/// replica signs with a key this one does not list.
struct ListsServed(Arc<Issuer>);

impl Check for ListsServed {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let issuer = &self.0;
            let mut served = Vec::new();
            for profile in status_lists::PROFILES {
                let stored = issuer
                    .store
                    .status_list(profile)
                    .map_err(|e| format!("status list {}: {e}", status_lists::name(profile)))?;
                let credential = stored.map(|list| list.credential).unwrap_or_default();
                served.push((status_lists::name(profile), credential));
            }
            let keys = issuer.keys().await.map_err(|e| e.to_string())?;
            lists_signed_by(&served, &keys.listed)
        })
    }
}

/// Each list in `served` (its name and the JWT served) is there and
/// signed by one of `keys`. When none signed it, the error names the
/// first key's failure.
fn lists_signed_by(served: &[(&str, String)], keys: &[Jwk]) -> Result<(), String> {
    for (name, list) in served {
        if list.is_empty() {
            return Err(format!("status list {name}: not signed yet"));
        }
        let first_failure = match keys.first() {
            Some(first) => signed_by(list, first).err(),
            None => Some("no key to check it with".to_owned()),
        };
        let Some(failure) = first_failure else {
            continue;
        };
        if !keys.iter().skip(1).any(|key| signed_by(list, key).is_ok()) {
            return Err(format!("status list {name}: {failure}"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use portitor_dcp::SigningKey;
    use tower::ServiceExt as _;

    #[tokio::test]
    async fn every_list_must_be_there_and_signed_by_the_key() {
        let key = SigningKey::generate().unwrap();
        let other = SigningKey::generate().unwrap();
        let signed = |by: &SigningKey| by.sign_json("k", "JWT", &serde_json::json!({})).unwrap();
        let public = [key.public_jwk()];
        let good = [("vc11", signed(&key)), ("vc20", signed(&key))];
        assert_eq!(lists_signed_by(&good, &public), Ok(()));
        let missing = [("vc11", signed(&key)), ("vc20", String::new())];
        assert_eq!(
            lists_signed_by(&missing, &public).unwrap_err(),
            "status list vc20: not signed yet"
        );
        let foreign = [("vc11", signed(&other)), ("vc20", signed(&key))];
        let err = lists_signed_by(&foreign, &public).unwrap_err();
        assert!(err.starts_with("status list vc11: not signed by"), "{err}");
        // a retired key the DID document lists is fine
        let with_retired = [key.public_jwk(), other.public_jwk()];
        assert_eq!(lists_signed_by(&foreign, &with_retired), Ok(()));
        // as a readiness check: 503
        let mut checks = HealthChecks::new();
        checks.add(
            "status-lists",
            blocking(move || lists_signed_by(&missing, &public)),
        );
        let app = portitor_runtime::health::router(Arc::new(checks));
        let request = axum::http::Request::get(portitor_runtime::health::READINESS_PATH)
            .body(axum::body::Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
