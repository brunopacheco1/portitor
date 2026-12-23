// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The cryptography of every TLS connection Portitor opens: `ring`, the
//! only crypto library we use (AGENTS.md, "Crypto").

use std::sync::Arc;

use rustls::crypto::CryptoProvider;

/// The TLS provider on `ring`. The one place that asks rustls for it.
///
/// rustls marks it as deprecated since 0.23.48, because `ring` has no
/// post-quantum key exchange. It still works and gets fixes. Changing the
/// library needs an ADR (`docs/RISKS_AND_TECHNICAL_DEBTS.md`, R-54).
#[expect(
    deprecated,
    reason = "ring is our only crypto library; the missing post-quantum key exchange is R-54"
)]
pub(crate) fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
