// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Where the data of harvested datasets may come from (ADR 0041,
//! decision 5): the hosts and `s3://` buckets of
//! `PORTITOR_DATASETS_ALLOWED_SOURCES`. Whoever can write the datasets
//! names their sources (`portitor:source`), so without this list they
//! could offer an internal service of the operator to a partner. Pure.

use std::collections::BTreeSet;
use std::net::Ipv6Addr;

use hyper::Uri;
use hyper::http::uri::Authority;
use portitor_dataplane::object_storage::parse_s3_uri;

/// The setting that holds the list.
pub const ALLOWED_SOURCES_SETTING: &str = "PORTITOR_DATASETS_ALLOWED_SOURCES";

/// One place data may come from. Hosts are in lower case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// A host, and its port. `None`: the default port of the source's
    /// scheme (443 for `https://`, 80 for `http://`).
    Host(String, Option<u16>),
    /// A bucket of the connector's object storage.
    Bucket(String),
}

impl std::fmt::Display for Place {
    /// As it is written in the setting.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(host, None) => f.write_str(host),
            Self::Host(host, Some(port)) => write!(f, "{host}:{port}"),
            Self::Bucket(bucket) => write!(f, "s3://{bucket}"),
        }
    }
}

/// The hosts and buckets a `portitor:source` may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedSources(BTreeSet<Place>);

impl AllowedSources {
    /// The list from the items of the setting: `data.example.com`,
    /// `files.internal:8443`, `[2001:db8::1]:8443` or `s3://bucket`. The
    /// order and repeated items do not matter.
    ///
    /// # Errors
    ///
    /// An item in another form (a URL, a path, a wildcard); the text names
    /// it.
    pub fn from_items(items: &[String]) -> Result<Self, String> {
        let mut places = BTreeSet::new();
        for item in items {
            let Some(place) = read_item(item) else {
                return Err(format!(
                    "{item:?} is neither a host (data.example.com, or with a port \
                     files.example.com:8443) nor a bucket (s3://my-bucket)"
                ));
            };
            places.insert(place);
        }
        Ok(Self(places))
    }

    /// Checks a dataset's source, an `http(s)` URL or an `s3://` object.
    ///
    /// # Errors
    ///
    /// Its host or bucket is not on the list, or cannot be read. The text
    /// names the host or bucket only: a URL may hold a secret.
    pub fn check(&self, source: &str) -> Result<(), String> {
        if let Some(object) = parse_s3_uri(source) {
            return self.check_place(&Place::Bucket(object.bucket));
        }
        let Some((host, port, is_default)) = host_and_port(source) else {
            return Err("names a source whose host cannot be read".to_owned());
        };
        // the port may be written in the list, also when it is the default
        if self.0.contains(&Place::Host(host.clone(), Some(port))) {
            return Ok(());
        }
        let port = if is_default { None } else { Some(port) };
        self.check_place(&Place::Host(host, port))
    }

    /// Whether `place` is on the list, as it is.
    fn check_place(&self, place: &Place) -> Result<(), String> {
        if self.0.contains(place) {
            return Ok(());
        }
        Err(format!(
            "names the source {place}, which is not in {ALLOWED_SOURCES_SETTING}"
        ))
    }
}

impl std::fmt::Display for AllowedSources {
    /// The items in a fixed order, so that the same list written in
    /// another order is the same rule (the rules version).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, place) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(",")?;
            }
            place.fmt(f)?;
        }
        Ok(())
    }
}

/// One item of the setting; `None` if it is in no known form.
fn read_item(item: &str) -> Option<Place> {
    if let Some(bucket) = item.strip_prefix("s3://") {
        // read as an object of that bucket, so that the rule for bucket
        // names is the one of `portitor:source`
        let object = parse_s3_uri(&format!("{item}/any"))?;
        // `s3://bucket/folder` is not a bucket
        return (object.bucket == bucket).then_some(Place::Bucket(object.bucket));
    }
    let authority: Authority = item.parse().ok()?;
    let port = authority.port_u16();
    // written again from its parts it must be the same: this refuses a user
    // name, an empty port and a port that is not a number
    let again = match port {
        Some(port) => format!("{}:{port}", authority.host()),
        None => authority.host().to_owned(),
    };
    if again != item {
        return None;
    }
    Some(Place::Host(normal_host(authority.host())?, port))
}

/// The host of an `http(s)` URL, the port it is fetched from, and whether
/// that is the default port of its scheme. Read with the URL type of the
/// HTTP client that fetches the source, so both see the same host.
fn host_and_port(url: &str) -> Option<(String, u16, bool)> {
    let url: Uri = url.parse().ok()?;
    let default = match url.scheme_str()? {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let host = normal_host(url.host()?)?;
    let port = url.port_u16().unwrap_or(default);
    Some((host, port, port == default))
}

/// A host in one way of writing: a name or an IPv4 address in lower case,
/// an IPv6 address in its short form. `None` for anything else, such as
/// a wildcard.
fn normal_host(host: &str) -> Option<String> {
    if let Some(inside) = host.strip_prefix('[') {
        let address: Ipv6Addr = inside.strip_suffix(']')?.parse().ok()?;
        return Some(format!("[{address}]"));
    }
    let known = |c: char| c.is_ascii_alphanumeric() || ['-', '.', '_'].contains(&c);
    if host.is_empty() || !host.chars().all(known) {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Result<AllowedSources, String> {
        let mut owned = Vec::new();
        for item in items {
            owned.push((*item).to_owned());
        }
        AllowedSources::from_items(&owned)
    }

    #[test]
    fn a_source_on_the_list_passes() {
        let allowed = list(&[
            "data.example.com",
            "files.internal:8443",
            "tls.internal:443",
            "file_server:8080",
            "10.0.0.5",
            "[2001:DB8::1]:9000",
            "s3://my-bucket",
        ])
        .unwrap();
        for source in [
            "https://data.example.com/a.csv",
            "http://data.example.com/a.csv?key=1",
            "https://DATA.example.com:443/a.csv",
            "https://files.internal:8443/a",
            "https://tls.internal/a",
            "http://tls.internal:443/a",
            "http://file_server:8080/a",
            "http://10.0.0.5/a",
            "http://[2001:db8:0:0::1]:9000/a",
            "s3://my-bucket/folder/a.csv",
        ] {
            assert_eq!(allowed.check(source), Ok(()), "{source}");
        }
    }

    #[test]
    fn any_other_source_is_refused() {
        let allowed = list(&["data.example.com", "files.internal:8443", "s3://my-bucket"]).unwrap();
        for (source, named) in [
            ("https://other.example.com/a", "other.example.com"),
            // a host that only looks like one of the list
            ("https://data.example.com.evil.example/a", "evil.example"),
            ("https://sub.data.example.com/a", "sub.data.example.com"),
            ("https://data.example.com./a", "data.example.com."),
            ("https://data.example.com@evil.example/a", "evil.example"),
            ("https://evil.example/data.example.com", "evil.example"),
            ("https://evil.example?data.example.com", "evil.example"),
            // another port, and the default port of another scheme
            ("https://data.example.com:8443/a", "data.example.com:8443"),
            ("https://data.example.com:80/a", "data.example.com:80"),
            ("https://files.internal/a", "files.internal"),
            ("http://169.254.169.254/latest", "169.254.169.254"),
            ("s3://other-bucket/a", "s3://other-bucket"),
            // a host is not a bucket
            ("https://my-bucket/a", "my-bucket"),
            ("s3://data.example.com/a", "s3://data.example.com"),
        ] {
            let error = allowed.check(source).unwrap_err();
            assert!(error.contains(named), "{source}: {error}");
        }
        for unreadable in [
            "https://",
            "https:///a",
            "https://exa mple.com/",
            r"https://data.example.com\@evil.example/",
            "ftp://data.example.com/a",
            "data.example.com",
            "s3://My-Bucket/a",
        ] {
            assert!(allowed.check(unreadable).is_err(), "{unreadable}");
        }
    }

    #[test]
    fn an_error_names_the_host_and_no_secret_of_the_url() {
        let allowed = list(&["data.example.com"]).unwrap();
        let error = allowed
            .check("https://user:password@other.example/a?token=secret")
            .unwrap_err();
        assert!(error.contains("other.example"), "{error}");
        for secret in ["user", "password", "token", "secret"] {
            assert!(!error.contains(secret), "{error}");
        }
    }

    #[test]
    fn an_item_in_another_form_is_refused_by_name() {
        for item in [
            "https://data.example.com",
            "data.example.com/a",
            "*.example.com",
            "*",
            "user@data.example.com",
            "data.example.com:",
            "data.example.com:x",
            "data.example.com:0443",
            "data.example.com:70000",
            "[::1",
            "2001:db8::1",
            "s3://",
            "s3://bucket/",
            "s3://bucket/folder",
            "s3://Bucket",
            "s3://*",
        ] {
            let error = list(&["ok.example", item]).unwrap_err();
            assert!(error.contains(item), "{item}: {error}");
        }
    }

    #[test]
    fn the_same_list_in_another_order_is_the_same_rule() {
        let one = list(&["b.example", "A.example:81", "s3://x", "b.example"]).unwrap();
        let other = list(&["s3://x", "a.example:81", "B.example"]).unwrap();
        assert_eq!(one, other);
        assert_eq!(one.to_string(), "a.example:81,b.example,s3://x");
    }
}
