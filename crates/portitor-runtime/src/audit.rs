// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The audit line of the management APIs (ADR 0025, "Audit"; ADR 0034;
//! TD-31): one JSON log line with the target [`AUDIT`] for every call
//! that changes something, every refused call, and every read that
//! returned a transfer's data address.
//!
//! The message is `management call`; the data plane writes its own line
//! with the same target (`data transfer done`, since 1.1).
//!
//! It goes to stdout with the other log lines (ADR 0023); the operator
//! ships and keeps it, and can select it by its target. It is never
//! exported as a span event. It holds: the component, the method and
//! the route (as the router names it, `/v1/transfers/{consumerPid}`),
//! the process ids from the path (only when the caller had a valid key
//! or token), the HTTP status, who called (`api-key`, or the token's
//! `iss` and `sub`), whether a data address was returned, and for a
//! refusal the reason, a fixed word. Never the key or the token.

use axum::extract::RawPathParams;

use crate::access::Actor;

/// The target of the audit lines: `"target":"portitor::audit"` in the
/// JSON log.
pub const AUDIT: &str = "portitor::audit";

/// What one audit line says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLine {
    /// `portitor-connector`, `portitor-identity` or `portitor-issuer`.
    pub component: &'static str,
    /// The HTTP method.
    pub method: String,
    /// The route as the router names it, with `{name}` for each id.
    pub route: String,
    /// The ids from the path, as `name=value` separated by spaces
    /// (`consumerPid=urn:uuid:...`); empty when the route has none, and
    /// when the caller had no valid key or token (left out of the line).
    pub process_ids: String,
    /// Who called; `None` when the call had no valid key or token.
    pub who: Option<Actor>,
    /// The HTTP status of the answer.
    pub result: u16,
    /// Whether the answer held a transfer's data address.
    pub data_address: bool,
    /// Why the call was refused (a 401, 403 or 503 from the check): a
    /// fixed word (`crate::access::reason`,
    /// `portitor_oauth2::Refusal::category`), never a text of the caller.
    pub reason: Option<&'static str>,
}

/// The ids of `params` as `name=value` pairs separated by spaces.
#[must_use]
pub fn process_ids(params: &RawPathParams) -> String {
    let mut pairs = Vec::new();
    for (name, value) in params {
        pairs.push(format!("{name}={value}"));
    }
    pairs.join(" ")
}

/// Writes `line` to the log, at level `INFO`, target [`AUDIT`].
pub fn write(line: &AuditLine) {
    let (actor, issuer, subject) = match &line.who {
        None => ("none", None, None),
        Some(Actor::ApiKey) => ("api-key", None, None),
        Some(Actor::Token { issuer, subject }) => {
            ("token", Some(issuer.as_str()), Some(subject.as_str()))
        }
    };
    let process_ids = if line.process_ids.is_empty() {
        None
    } else {
        Some(line.process_ids.as_str())
    };
    // `Option` fields are left out of the line when `None`
    tracing::info!(
        target: AUDIT,
        component = line.component,
        method = %line.method,
        route = %line.route,
        processIds = process_ids,
        result = line.result,
        actor,
        issuer,
        subject,
        dataAddress = line.data_address,
        reason = line.reason,
        "management call"
    );
}
