// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Transfer process protocol (DSP 2025-1, section "Transfer Process
//! Protocol"): message types and the state machine. Pure logic, no I/O.
//!
//! As for negotiations, both parties track the same state, and a state
//! changes when a message has been acknowledged by the other party, so the
//! same [`next_state`] serves the provider and the consumer.

use serde::{Deserialize, Serialize};

use crate::Context;

pub mod consumer;
pub mod provider;

type_tag!(
    /// `@type: TransferRequestMessage`
    TransferRequestMessageType,
    "TransferRequestMessage"
);
type_tag!(
    /// `@type: TransferStartMessage`
    TransferStartMessageType,
    "TransferStartMessage"
);
type_tag!(
    /// `@type: TransferSuspensionMessage`
    TransferSuspensionMessageType,
    "TransferSuspensionMessage"
);
type_tag!(
    /// `@type: TransferCompletionMessage`
    TransferCompletionMessageType,
    "TransferCompletionMessage"
);
type_tag!(
    /// `@type: TransferTerminationMessage`
    TransferTerminationMessageType,
    "TransferTerminationMessage"
);
type_tag!(
    /// `@type: TransferProcess`
    TransferProcessType,
    "TransferProcess"
);
type_tag!(
    /// `@type: TransferError`
    TransferErrorType,
    "TransferError"
);
type_tag!(
    /// `@type: DataAddress`
    DataAddressType,
    "DataAddress"
);
type_tag!(
    /// `@type: EndpointProperty`
    EndpointPropertyType,
    "EndpointProperty"
);

/// The states of a transfer process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TransferState {
    /// The consumer requested a dataset under an agreement.
    Requested,
    /// The data is available to the consumer, or the provider is pushing it.
    Started,
    /// Either party suspended the transfer; it may start again.
    Suspended,
    /// Either party completed the transfer. Terminal.
    Completed,
    /// Either party ended the transfer. Terminal.
    Terminated,
}

impl TransferState {
    /// Whether no message may move the transfer any more.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Terminated)
    }
}

pub use crate::Role;
/// Why a transfer ended, and when it was stored and last written (TD-81):
/// the same shapes as a negotiation's (TD-62).
pub use crate::negotiation::{StoredTimes, Termination};

impl Termination {
    /// The termination that the transfer's `msg`, sent by `by`, says (DSP
    /// 2025-1, "Transfer Termination Message": `code` and `reason`).
    #[must_use]
    pub fn of_transfer(msg: &TransferTerminationMessage, by: Role) -> Self {
        Self::from_message(by, msg.code.as_deref(), &msg.reason)
    }

    /// The transfer termination in `body`, our own message as it was sent
    /// by `by`; `None` if `body` is not one.
    #[must_use]
    pub fn of_sent_transfer(body: &serde_json::Value, by: Role) -> Option<Self> {
        let msg: TransferTerminationMessage = serde_json::from_value(body.clone()).ok()?;
        Some(Self::of_transfer(&msg, by))
    }
}

/// What a message does to the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transition {
    /// `TransferRequestMessage` (consumer).
    Request,
    /// `TransferStartMessage`: the provider starts a requested transfer;
    /// either party starts a suspended one again.
    Start,
    /// `TransferSuspensionMessage` (either party).
    Suspend,
    /// `TransferCompletionMessage` (either party).
    Complete,
    /// `TransferTerminationMessage` (either party).
    Terminate,
}

impl Transition {
    /// A stable name, for storage.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Start => "start",
            Self::Suspend => "suspend",
            Self::Complete => "complete",
            Self::Terminate => "terminate",
        }
    }

    /// The transition with this [`Transition::name`].
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Request,
            Self::Start,
            Self::Suspend,
            Self::Complete,
            Self::Terminate,
        ]
        .into_iter()
        .find(|t| t.name() == name)
    }
}

impl crate::ProcessState for TransferState {
    const PROCESS: &'static str = "transfer";
    type Transition = Transition;
    const TERMINATE: Transition = Transition::Terminate;

    fn is_terminal(self) -> bool {
        TransferState::is_terminal(self)
    }

    fn next_state(
        from: Option<Self>,
        transition: Transition,
        sender: Role,
    ) -> Result<Self, TransitionError> {
        next_state(from, transition, sender)
    }
}

/// Why a message cannot move the transfer.
pub type TransitionError = crate::TransitionError<TransferState, Transition>;

/// The state after `sender` sends `transition` in state `from` (`None`: no
/// transfer yet), following the DSP 2025-1 transfer process state machine:
///
/// - REQUESTED by the consumer; then STARTED by the provider, or TERMINATED
///   by either party;
/// - from STARTED, either party may complete, suspend or terminate;
/// - from SUSPENDED, either party may start again or terminate;
/// - COMPLETED and TERMINATED are final.
///
/// # Errors
///
/// When the state is terminal, the message is not allowed in that state,
/// or the sender may not send it there.
pub fn next_state(
    from: Option<TransferState>,
    transition: Transition,
    sender: Role,
) -> Result<TransferState, TransitionError> {
    use Role::{Consumer, Provider};
    use TransferState as S;
    use Transition as T;

    if let Some(s) = from.filter(|s| s.is_terminal()) {
        return Err(TransitionError::Terminal(s));
    }
    let next = match (from, transition, sender) {
        (None, T::Request, Consumer) => S::Requested,
        (None, T::Request, Provider) | (Some(S::Requested), T::Start, Consumer) => {
            return Err(TransitionError::WrongSender { transition, sender });
        }
        (Some(S::Requested), T::Start, Provider) | (Some(S::Suspended), T::Start, _) => S::Started,
        (Some(S::Started), T::Suspend, _) => S::Suspended,
        (Some(S::Started), T::Complete, _) => S::Completed,
        (Some(_), T::Terminate, _) => S::Terminated,
        _ => return Err(TransitionError::NotAllowed { from, transition }),
    };
    Ok(next)
}

/// A property of a [`DataAddress`], for example `authorization`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointProperty {
    /// Type marker.
    #[serde(rename = "@type")]
    pub kind: EndpointPropertyType,
    /// The property name.
    pub name: String,
    /// The property value.
    pub value: String,
}

impl EndpointProperty {
    /// Builds a property.
    #[must_use]
    pub fn new(name: &str, value: &str) -> Self {
        Self {
            kind: EndpointPropertyType,
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }
}

/// Where and how to reach the data: the provider's endpoint in a pull
/// transfer, or the consumer's in a push transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataAddress {
    /// Type marker.
    #[serde(rename = "@type")]
    pub kind: DataAddressType,
    /// The kind of transport, which defines the required properties.
    pub endpoint_type: String,
    /// The endpoint address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Transport-specific properties, for example `authorization` (an
    /// opaque token) and `authType` (for example `bearer`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoint_properties: Vec<EndpointProperty>,
}

impl DataAddress {
    /// The value of the first property with this name.
    #[must_use]
    pub fn property(&self, name: &str) -> Option<&str> {
        self.endpoint_properties
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.value.as_str())
    }
}

/// The format of a push transfer over HTTP: the provider sends the data
/// to the consumer's endpoint (ADR 0027). The name EDC and its data plane
/// Siglet use, next to `HttpData-PULL`.
pub const HTTP_DATA_PUSH: &str = "HttpData-PUSH";

/// The `endpointType` of a push transfer's `dataAddress`: the Data Plane
/// Signaling HTTP transfer profile's push type
/// (`eclipse-dataplane-signaling/profiles`, `specifications/profiles/http.md`
/// and `schemas/http/data-address-schema.json`, last changed 2026-09-25;
/// ADR 0027).
pub const HTTP_PUSH_ENDPOINT_TYPE: &str = "https://w3id.org/dspace-sig/profile/http-push";

/// Whether `format` is a push format: a transfer request in it must carry
/// a `dataAddress` (DSP 2025-1, "Transfer Request Message": the
/// `dataAddress` "MUST only be provided if the `format` REQUIRES a push
/// transfer").
#[must_use]
pub fn is_push_format(format: &str) -> bool {
    format == HTTP_DATA_PUSH
}

/// Checks the consumer's `dataAddress` of a push transfer (ADR 0027,
/// section 1): `endpointType` is [`HTTP_PUSH_ENDPOINT_TYPE`], an
/// `endpoint` is given, and when an `authorization` property is present
/// its `authType` is `bearer`, the only type of the HTTP profile. Whether
/// the endpoint is an `https://` URL is checked by the adapter, which
/// knows the connector's `PORTITOR_ALLOW_HTTP`.
///
/// # Errors
///
/// The reason, without the token.
pub fn check_push_address(address: &DataAddress) -> Result<(), String> {
    if address.endpoint_type != HTTP_PUSH_ENDPOINT_TYPE {
        return Err(format!(
            "the dataAddress of a push transfer has endpointType {HTTP_PUSH_ENDPOINT_TYPE}"
        ));
    }
    if address.endpoint.as_deref().is_none_or(str::is_empty) {
        return Err("the dataAddress of a push transfer has an endpoint".to_owned());
    }
    if address.property("authorization").is_some()
        && !address
            .property("authType")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"))
    {
        return Err("the authorization of a push dataAddress has authType bearer".to_owned());
    }
    Ok(())
}

/// `TransferRequestMessage`, sent by the consumer to start a transfer
/// under an agreement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequestMessage {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferRequestMessageType,
    /// The consumer's process id.
    pub consumer_pid: String,
    /// The agreement the transfer is made under.
    pub agreement_id: String,
    /// A format of one of the dataset's distributions.
    pub format: String,
    /// Where to push the data; only for push transfers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_address: Option<DataAddress>,
    /// Where the provider sends its messages.
    pub callback_address: String,
}

/// `TransferStartMessage`: sent by the provider to start a transfer, or
/// by either party to start a suspended transfer again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStartMessage {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferStartMessageType,
    /// The provider's process id.
    pub provider_pid: String,
    /// The consumer's process id.
    pub consumer_pid: String,
    /// Where to get the data; required for pull transfers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_address: Option<DataAddress>,
}

/// `TransferCompletionMessage`, sent by either party.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferCompletionMessage {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferCompletionMessageType,
    /// The provider's process id.
    pub provider_pid: String,
    /// The consumer's process id.
    pub consumer_pid: String,
}

/// `TransferSuspensionMessage`, sent by either party.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSuspensionMessage {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferSuspensionMessageType,
    /// The provider's process id.
    pub provider_pid: String,
    /// The consumer's process id.
    pub consumer_pid: String,
    /// Implementation-specific code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Reasons, in any form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reason: Vec<serde_json::Value>,
}

/// `TransferTerminationMessage`, sent by either party.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferTerminationMessage {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferTerminationMessageType,
    /// The provider's process id.
    pub provider_pid: String,
    /// The consumer's process id.
    pub consumer_pid: String,
    /// Implementation-specific code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Reasons, in any form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reason: Vec<serde_json::Value>,
}

/// `TransferProcess`: the acknowledgement of a message, and the answer
/// to a state query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProcess {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferProcessType,
    /// The provider's process id.
    pub provider_pid: String,
    /// The consumer's process id.
    pub consumer_pid: String,
    /// The current state.
    pub state: TransferState,
}

impl TransferProcess {
    /// Builds the acknowledgement.
    #[must_use]
    pub fn new(provider_pid: &str, consumer_pid: &str, state: TransferState) -> Self {
        Self {
            context: Context::default(),
            kind: TransferProcessType,
            provider_pid: provider_pid.to_owned(),
            consumer_pid: consumer_pid.to_owned(),
            state,
        }
    }
}

/// `TransferError`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferError {
    /// JSON-LD context.
    #[serde(rename = "@context")]
    pub context: Context,
    /// Message type.
    #[serde(rename = "@type")]
    pub kind: TransferErrorType,
    /// The provider's process id.
    pub provider_pid: String,
    /// The consumer's process id.
    pub consumer_pid: String,
    /// Implementation-specific code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Reasons, in any form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reason: Vec<serde_json::Value>,
}

impl TransferError {
    /// Builds an error with one reason.
    #[must_use]
    pub fn new(provider_pid: &str, consumer_pid: &str, code: &str, reason: &str) -> Self {
        Self {
            context: Context::default(),
            kind: TransferErrorType,
            provider_pid: provider_pid.to_owned(),
            consumer_pid: consumer_pid.to_owned(),
            code: Some(code.to_owned()),
            reason: vec![serde_json::Value::String(reason.to_owned())],
        }
    }
}
