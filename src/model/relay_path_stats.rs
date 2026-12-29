//! Relay path counters (issue #1130): the totals the Settings > Relay
//! "Connections" panel and `claudette relay stats` show. Counts and
//! durations only, kept on this machine.

use serde::Serialize;

/// A path a relayed session's traffic can take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayPathKind {
    /// The relay's blind pipe, inside Noise.
    Pipe,
    /// Direct WSS to the host, after an upgrade.
    Direct,
    /// iroh (`relay/PROTOCOL.md` §14). Not built yet: always zero.
    Iroh,
}

impl RelayPathKind {
    /// Every kind, in display order.
    pub const ALL: [RelayPathKind; 3] = [Self::Pipe, Self::Direct, Self::Iroh];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pipe => "pipe",
            Self::Direct => "direct",
            Self::Iroh => "iroh",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pipe" => Some(Self::Pipe),
            "direct" => Some(Self::Direct),
            "iroh" => Some(Self::Iroh),
            _ => None,
        }
    }

    /// Position in [`Self::ALL`], for per-path arrays.
    pub fn index(self) -> usize {
        match self {
            Self::Pipe => 0,
            Self::Direct => 1,
            Self::Iroh => 2,
        }
    }
}

/// Which end of a relayed session this machine was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RelaySessionSide {
    /// This machine served the session.
    Host,
    /// This machine connected to another device.
    Guest,
}

impl RelaySessionSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Guest => "guest",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "host" => Some(Self::Host),
            "guest" => Some(Self::Guest),
            _ => None,
        }
    }
}

/// Totals for one path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelayPathTotals {
    pub path: RelayPathKind,
    /// Sessions that spent time or bytes on this path.
    pub sessions: u64,
    pub duration_ms: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Direct-upgrade attempts and their outcomes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RelayUpgradeTotals {
    /// Direct offers sent (as host) or received (as guest).
    pub offers: u64,
    /// Upgrades tried: probes started (as guest), or upgrade requests
    /// that reached this machine's listener for a live session (as host).
    pub attempts: u64,
    pub succeeded: u64,
    pub failed: u64,
    /// Sessions that went back to the pipe after running direct.
    pub fallbacks: u64,
}

/// How long rows are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RelayStatsRetention {
    pub days: u32,
    pub max_sessions: u32,
}

/// Every counter this machine kept, over the retention window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelayPathStats {
    pub retention: RelayStatsRetention,
    /// The oldest session kept, ms since the epoch. `None` with no rows.
    pub since_ms: Option<u64>,
    pub sessions: u64,
    pub host_sessions: u64,
    pub guest_sessions: u64,
    /// One entry per path kind, always all three, in display order.
    pub paths: Vec<RelayPathTotals>,
    pub upgrades: RelayUpgradeTotals,
}
