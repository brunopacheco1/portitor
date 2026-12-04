// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Scopes of an access token, in the grammar of Eclipse EDC's
//! management API (decision record "scope-based API authorization",
//! 2026-06-06; ADR 0025 and ADR 0034):
//!
//! ```text
//! <api>[:<resource>]:read|write|admin
//! ```
//!
//! `write` includes `read`. Portitor has one participant per connector,
//! so `admin` (in EDC: across participant contexts) is taken as `write`.
//! The APIs are `management-api` (connector), `identity-api` (identity
//! component) and `issuer-admin-api` (issuer), as in EDC. A scope with a
//! resource grants that resource only; the one resource Portitor asks
//! for is `edrs` (the data address of a transfer, EDC's "endpoint data
//! reference").
//!
//! Scope values that do not fit the grammar (`openid`, `profile`) are
//! ignored: a token carries the scopes of every service it is meant for.

/// The access a scope gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Read calls (`GET`, and the `POST` calls that only read).
    Read,
    /// Calls that change something, and the read calls.
    Write,
}

/// One scope value that fits the grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// The API, for example `management-api`.
    pub api: String,
    /// The resource, for example `edrs`; `None` for the whole API.
    pub resource: Option<String>,
    /// What the scope allows; `admin` is read as [`Level::Write`].
    pub level: Level,
}

impl Scope {
    /// Reads one scope value; `None` when it does not fit the grammar.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split(':').collect();
        let (api, resource, level) = match parts.as_slice() {
            [api, level] => (*api, None, *level),
            [api, resource, level] => (*api, Some(*resource), *level),
            _ => return None,
        };
        let level = match level {
            "read" => Level::Read,
            "write" | "admin" => Level::Write,
            _ => return None,
        };
        if api.is_empty() || resource.is_some_and(str::is_empty) {
            return None;
        }
        Some(Self {
            api: api.to_owned(),
            resource: resource.map(str::to_owned),
            level,
        })
    }
}

/// The scopes of one token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scopes(Vec<Scope>);

impl Scopes {
    /// Reads the `scope` claim: values separated by spaces (RFC 8693,
    /// section 4.2, which RFC 9068 section 2.2.3 refers to). Values
    /// outside the grammar are dropped.
    #[must_use]
    pub fn from_claim(claim: &str) -> Self {
        let mut scopes = Vec::new();
        for value in claim.split(' ') {
            if let Some(scope) = Scope::parse(value) {
                scopes.push(scope);
            }
        }
        Self(scopes)
    }

    /// Whether a scope for the whole `api` gives at least `needed`.
    #[must_use]
    pub fn allow(&self, api: &str, needed: Level) -> bool {
        self.0
            .iter()
            .any(|scope| scope.api == api && scope.resource.is_none() && scope.level >= needed)
    }

    /// Whether a scope for `resource` of `api` gives at least `needed`.
    /// A scope for the whole API does not: a resource is named on
    /// purpose (the data address needs `management-api:edrs:read`).
    #[must_use]
    pub fn allow_resource(&self, api: &str, resource: &str, needed: Level) -> bool {
        self.0.iter().any(|scope| {
            scope.api == api && scope.resource.as_deref() == Some(resource) && scope.level >= needed
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_edc_scopes_and_ignores_the_rest() {
        let scopes = Scopes::from_claim(
            "openid profile management-api:read management-api:edrs:read identity-api:admin bad:: :read",
        );
        assert!(scopes.allow("management-api", Level::Read));
        assert!(!scopes.allow("management-api", Level::Write));
        assert!(scopes.allow_resource("management-api", "edrs", Level::Read));
        // admin is write; write includes read
        assert!(scopes.allow("identity-api", Level::Write));
        assert!(scopes.allow("identity-api", Level::Read));
        assert!(!scopes.allow("issuer-admin-api", Level::Read));
    }

    #[test]
    fn a_whole_api_scope_does_not_give_a_resource() {
        let scopes = Scopes::from_claim("management-api:admin");
        assert!(scopes.allow("management-api", Level::Write));
        assert!(!scopes.allow_resource("management-api", "edrs", Level::Read));
    }

    #[test]
    fn a_resource_scope_does_not_give_the_whole_api() {
        let scopes = Scopes::from_claim("management-api:edrs:write");
        assert!(!scopes.allow("management-api", Level::Read));
        assert!(scopes.allow_resource("management-api", "edrs", Level::Read));
    }

    #[test]
    fn read_does_not_give_write_and_other_apis_give_nothing() {
        let scopes = Scopes::from_claim("management-api:read identity-api:write");
        assert!(!scopes.allow("management-api", Level::Write));
        assert!(!scopes.allow("issuer-admin-api", Level::Read));
        assert!(!scopes.allow_resource("identity-api", "edrs", Level::Read));
        // an edrs read scope does not give edrs write
        let scopes = Scopes::from_claim("management-api:edrs:read");
        assert!(!scopes.allow_resource("management-api", "edrs", Level::Write));
        // scope values are separated by single spaces; others are not split
        let scopes = Scopes::from_claim("management-api:read\tidentity-api:read");
        assert!(!scopes.allow("management-api", Level::Read));
        assert!(Scopes::from_claim("").0.is_empty());
    }

    #[test]
    fn malformed_values_are_not_scopes() {
        for value in [
            "",
            "read",
            "management-api",
            "management-api:delete",
            ":read",
            "management-api::read",
            "a:b:c:read",
            "management-api:READ",
        ] {
            assert_eq!(Scope::parse(value), None, "{value}");
        }
    }
}
