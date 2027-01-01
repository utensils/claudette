//! Client for the optional Claudette relay (`relay/PROTOCOL.md`, protocol
//! version 1; tracking issue #1111).
//!
//! Layers, bottom up:
//! - [`encoding`], [`layouts`]: strict base64url, the canonical relay
//!   origin and every signed binary layout, pinned by the protocol's test
//!   vectors.
//! - [`device_log`], [`pins`]: device-log validation (§6.3), pinning,
//!   rollback / fork / identity-change detection (§6.6, §6.7).
//! - `root_check`: tells a rewritten account root from a rollback when
//!   only the end of a log was fetched (§6.6).
//! - [`http`], [`api`], [`discovery`], [`tokens`]: the HTTPS API, the
//!   capability handshake, and token storage (OS keychain only) with
//!   single-flight refresh and device-key recovery.
//! - [`identities`]: which keychain item holds the device key for each
//!   relay origin: one key per relay (#1176).
//! - [`enrol`]: root, ticket, sign-in and headless enrolment with the
//!   mandatory fingerprint checks.
//! - [`channels`]: a small Phoenix Channels v2 client.
//! - `refusals`: when a refused control socket is only retried slowly (#1169).
//! - [`signaling`]: presence and connect request / response
//!   verification.
//! - [`client`]: [`RelayClient`], which ties them together for one relay.
//! - [`session`]: relayed sessions over the blind pipe (Noise, the
//!   guest transport, the host's logical sessions).
//! - [`grants`]: the host's person grants for other accounts (#1126).
//! - [`path_stats`]: local counters of which path each session ran on
//!   (#1130).
//! - [`teams`]: teams, team presence, invites and teammates' pinned logs
//!   (§12).
//! - [`push`]: push-token registration and the host's content-free wake
//!   requests (§13).
//! - [`mailbox`]: the phase 3 envelope and page sealing (§21, §22),
//!   pure code with no I/O.
//! - [`pages`]: public pages and private links from the app (§22, #1283).
//! - [`share`]: sharing documents through the mailbox, and receiving
//!   them (§21, #1282).
//!
//! Nothing here runs unless the relay is enabled: see
//! [`RelayClient::start_if_enabled`].

pub mod api;
pub mod channels;
pub mod client;
pub mod control;
pub mod device_log;
pub mod discovery;
pub mod encoding;
pub mod enrol;
pub mod error;
pub mod grants;
pub mod http;
pub mod identities;
pub mod layouts;
pub mod mailbox;
mod own_log;
pub mod pages;
pub mod path_stats;
pub mod pins;
pub mod push;
pub(crate) mod refusals;
mod root_check;
pub mod session;
pub mod share;
pub mod signaling;
pub mod teams;
pub mod tokens;

#[cfg(test)]
mod tests;

pub use client::{
    AccountStatus, ApprovedEnrolment, CreatedTicket, EnrolmentStatus, EnrolmentWaiter, OwnDevice,
    RelayClient, RelayDeps, RelaySettings, SETTING_DIRECT, SETTING_ENABLED, SETTING_URL,
    TicketInput, direct_connections_enabled,
};
pub use error::{ErrorCode, RelayError, RemoteError};
pub use pins::{FirstContact, IdentityChange};
