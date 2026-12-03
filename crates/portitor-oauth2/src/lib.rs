// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! OAuth 2.0 access tokens on the management APIs (ADR 0034): a person
//! or an application of the participant signs in at the participant's
//! own identity provider and calls a management API with the access
//! token it got there.
//!
//! - [`token`]: checks a token as RFC 9068, section 4 says: signature,
//!   `iss`, `aud`, `exp`, `nbf` and the `typ` header.
//! - [`jwks`]: the identity provider's public keys (RFC 7517 JWK Set).
//! - [`scope`]: what the token allows, in Eclipse EDC's grammar
//!   `<api>[:<resource>]:read|write|admin`.
//!
//! Pure: no I/O. Fetching and caching the JWK Set is the runtime's
//! adapter (`portitor_runtime::access`).

pub mod jwks;
pub mod scope;
pub mod token;

pub use jwks::KeySet;
pub use scope::{Level, Scope, Scopes};
pub use token::{AccessToken, Expected, Refusal, UnverifiedToken};
