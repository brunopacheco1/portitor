// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! What a bundle file is ([`Role`]) and the media types it may have
//! ([`MediaType`]), as a manifest entry writes them (ADR 0005, "Bundle
//! format").

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// The media type `text` of a file with the role `role`.
///
/// - A known role: one of the three media types this version reads,
///   nothing else.
/// - A role this version does not know ([`Role::Unknown`]): any text
///   with the shape of a media type ([`is_media_type_shape`]). The file
///   is skipped, so its media type is not used; a later role may need a
///   type outside today's three (for example `application/json`), and
///   that must not make a 1.0 connector refuse the whole bundle (ADR
///   0005, amended in 0.13).
///
/// # Errors
/// What is wrong with `text`.
pub(super) fn media_type_for(role: &Role, text: &str) -> Result<MediaType, String> {
    if let Some(known) = MediaType::from_text(text) {
        return Ok(known);
    }
    if role.is_known() {
        return Err(format!(
            "{text:?} is not text/turtle, application/n-triples or application/ld+json"
        ));
    }
    if is_media_type_shape(text) {
        Ok(MediaType::Other)
    } else {
        Err("not a media type (type/subtype, RFC 6838 section 4.2)".to_owned())
    }
}

/// Whether `text` has the shape of a media type without parameters:
/// `type/subtype`, each a restricted name of RFC 6838 section 4.2.
#[must_use]
pub fn is_media_type_shape(text: &str) -> bool {
    match text.split_once('/') {
        Some((type_name, subtype_name)) => {
            is_restricted_name(type_name) && is_restricted_name(subtype_name)
        }
        None => false,
    }
}

/// RFC 6838 section 4.2, `restricted-name`: 1 to 127 characters, the
/// first a letter or a digit, the others letters, digits or one of
/// `! # $ & - ^ _ . +`. So no space, no `/`, no `;` and nothing that is
/// not ASCII: safe to log.
fn is_restricted_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    name.len() <= 127
        && first.is_ascii_alphanumeric()
        && characters.all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
}

/// The media types a bundle file may have. RDF/XML is not one of them
/// (ADR 0005: no Portitor binary parses RDF/XML).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaType {
    /// Turtle.
    #[serde(rename = "text/turtle")]
    Turtle,
    /// N-Triples.
    #[serde(rename = "application/n-triples")]
    NTriples,
    /// JSON-LD (here only for JSON-LD contexts).
    #[serde(rename = "application/ld+json")]
    JsonLd,
    /// A media type this version does not read. Only a file whose role
    /// is [`Role::Unknown`] has it, and such a file is skipped, so the
    /// text is not kept. Never written and never read by this name: the
    /// two `skip` attributes make serde refuse both.
    #[serde(skip_serializing, skip_deserializing)]
    Other,
}

impl MediaType {
    /// The media type as written in HTTP and in the manifest.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Turtle => "text/turtle",
            Self::NTriples => "application/n-triples",
            Self::JsonLd => "application/ld+json",
            // the real text was not kept; this is HTTP's "some bytes"
            Self::Other => "application/octet-stream",
        }
    }

    /// The media type written as `text`, if it is one of the three this
    /// version reads (exactly as [`MediaType::as_str`] writes them).
    #[must_use]
    pub fn from_text(text: &str) -> Option<Self> {
        [Self::Turtle, Self::NTriples, Self::JsonLd]
            .into_iter()
            .find(|known| known.as_str() == text)
    }
}

/// What a bundle file is for. In JSON an object with a `type`, for
/// example `{"type": "datasets", "accessRights": ["…/PUBLIC"]}`.
///
/// The four known roles are read strictly: a field they do not have is
/// an error. A role object whose `type` this version does not know is
/// read as [`Role::Unknown`], whatever other fields it has: a later
/// version of the format may add roles, and a reader of this version
/// skips such a file (ADR 0005, amended in 0.13). How it is read is in
/// `impl Deserialize for Role` below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// SHACL shapes for dataset metadata, for the datasets whose
    /// `dct:accessRights` is one of these IRIs (for example
    /// `http://publications.europa.eu/resource/authority/access-right/PUBLIC`).
    Datasets {
        /// The `dct:accessRights` IRIs the shapes apply to, at least one.
        access_rights: Vec<String>,
    },
    /// SHACL shapes for DSP messages.
    Messages {},
    /// Ontologies and code lists, as data for `sh:class` checks.
    Vocabulary {},
    /// A JSON-LD context, standing for the context at `url`. The
    /// validator uses it instead of fetching `url`.
    Context {
        /// The context URL it stands for.
        url: String,
    },
    /// A role this version does not know. The file is skipped: not
    /// fetched, not checked, not used. Never written: the build tool
    /// refuses it.
    Unknown {
        /// The role's `type` as the manifest writes it.
        type_name: String,
    },
}

impl Role {
    /// Whether this version knows the role, so that it uses the file.
    #[must_use]
    pub fn is_known(&self) -> bool {
        !matches!(self, Role::Unknown { .. })
    }
}

/// The longest `type` of a role, in bytes.
pub const MAX_ROLE_TYPE_LEN: usize = 64;

/// Whether `type_name` may be the `type` of a role: 1 to
/// [`MAX_ROLE_TYPE_LEN`] ASCII letters, digits, `-` or `_`, starting
/// with a letter. Every role name of a later version must fit; the rule
/// also keeps an unknown name safe to write into a log line.
#[must_use]
pub fn is_role_type_name(type_name: &str) -> bool {
    type_name.len() <= MAX_ROLE_TYPE_LEN
        && type_name.starts_with(|first: char| first.is_ascii_alphabetic())
        && type_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The known roles exactly as JSON writes them. serde's derive reads and
/// writes this enum; [`Role`] is the same plus [`Role::Unknown`].
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum KnownRole {
    #[serde(rename_all = "camelCase")]
    Datasets {
        access_rights: Vec<String>,
    },
    // Written `Messages {}` rather than `Messages`: serde refuses unknown
    // fields only in variants with braces.
    Messages {},
    Vocabulary {},
    Context {
        url: String,
    },
}

/// The `type` values of [`KnownRole`].
const KNOWN_ROLE_TYPES: [&str; 4] = ["datasets", "messages", "vocabulary", "context"];

impl From<KnownRole> for Role {
    fn from(known: KnownRole) -> Self {
        match known {
            KnownRole::Datasets { access_rights } => Role::Datasets { access_rights },
            KnownRole::Messages {} => Role::Messages {},
            KnownRole::Vocabulary {} => Role::Vocabulary {},
            KnownRole::Context { url } => Role::Context { url },
        }
    }
}

/// Only the `type` of a role object; every other field is passed over.
#[derive(Deserialize)]
struct RoleTypeOnly {
    #[serde(rename = "type")]
    type_name: String,
}

// Reading a role in two steps (docs/RUST-IDIOMS.md, "Reading JSON in two
// steps"). serde's derive cannot say "strict for the names I know, open
// for the others", so the rule is written out here:
//
// 1. Keep the role's JSON text as it is (`RawValue`) and read only its
//    `type` from it. A role that is not an object, or has no `type`
//    that is a string, is an error.
// 2. A known `type`: read the same text again as `KnownRole`, strictly
//    (an unknown field is an error). Any other `type`: `Role::Unknown`,
//    and the other fields are not looked at.
impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;

        let text = Box::<RawValue>::deserialize(deserializer)?;
        // serde would also read `RoleTypeOnly` from a JSON array
        // (`["messages"]`), so the object is asked for here
        if !text.get().starts_with('{') {
            return Err(D::Error::custom("role: not a JSON object"));
        }
        let RoleTypeOnly { type_name } =
            serde_json::from_str(text.get()).map_err(|e| D::Error::custom(format!("role: {e}")))?;
        if KNOWN_ROLE_TYPES.contains(&type_name.as_str()) {
            let known: KnownRole = serde_json::from_str(text.get())
                .map_err(|e| D::Error::custom(format!("role {type_name}: {e}")))?;
            return Ok(known.into());
        }
        // `Messages` for `messages` is a spelling mistake, not a role of a
        // later version: skipping it would leave its rules unchecked
        // with only a warning
        if let Some(known) = KNOWN_ROLE_TYPES
            .iter()
            .find(|known| known.eq_ignore_ascii_case(&type_name))
        {
            return Err(D::Error::custom(format!(
                "role: type {type_name} is not known; the type is written {known}"
            )));
        }
        if !is_role_type_name(&type_name) {
            return Err(D::Error::custom(format!(
                "role: type must be 1 to {MAX_ROLE_TYPE_LEN} letters, digits, '-' or '_', \
                 starting with a letter"
            )));
        }
        Ok(Role::Unknown { type_name })
    }
}

// Writing: the known roles as `KnownRole` writes them. An unknown role
// cannot be written, because its other fields were not kept; nothing
// writes one (the build tool refuses it before).
impl Serialize for Role {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let known = match self.clone() {
            Role::Datasets { access_rights } => KnownRole::Datasets { access_rights },
            Role::Messages {} => KnownRole::Messages {},
            Role::Vocabulary {} => KnownRole::Vocabulary {},
            Role::Context { url } => KnownRole::Context { url },
            Role::Unknown { type_name } => {
                return Err(serde::ser::Error::custom(format!(
                    "a file with the unknown role {type_name} cannot be written"
                )));
            }
        };
        known.serialize(serializer)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn restricted_names_follow_rfc_6838() {
        for good in [
            "text/turtle",
            "a/b",
            "application/vnd.x-y_z.1+json",
            "1a/2b!#$&^",
        ] {
            assert!(is_media_type_shape(good), "{good}");
        }
        for bad in [
            "", "text", "text/", "/x", "a/b/c", "a /b", "a/b;c=d", "+a/b", "a/.b", "\u{e9}/b",
        ] {
            assert!(!is_media_type_shape(bad), "{bad}");
        }
    }

    #[test]
    fn a_role_type_is_a_short_name() {
        let longest = "x".repeat(MAX_ROLE_TYPE_LEN);
        for good in ["policies", "policy-shapes_2", longest.as_str()] {
            assert!(is_role_type_name(good), "{good}");
        }
        let too_long = "x".repeat(MAX_ROLE_TYPE_LEN + 1);
        for bad in ["", "two words", "9lives", "line\nbreak", too_long.as_str()] {
            assert!(!is_role_type_name(bad), "{bad}");
        }
    }

    /// A known role is read only as JSON writes it; an unknown one is
    /// kept by its type, and never written.
    #[test]
    fn roles_are_read_and_written() {
        let role: Role = serde_json::from_value(serde_json::json!({"type": "messages"})).unwrap();
        assert!(role.is_known());
        assert_eq!(
            serde_json::to_value(&role).unwrap(),
            serde_json::json!({"type": "messages"})
        );
        let unknown: Role =
            serde_json::from_value(serde_json::json!({"type": "policies", "level": 1})).unwrap();
        assert!(!unknown.is_known());
        assert!(serde_json::to_value(&unknown).is_err());
        assert!(serde_json::from_value::<Role>(serde_json::json!({"type": "context"})).is_err());
    }
}
