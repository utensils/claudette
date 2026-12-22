//! Driving an agent's chat session, whoever is doing the driving.

mod branch;
pub mod deadline;
mod locks;
mod types;

pub use branch::branch_shas;
pub use locks::{SEND_WAIT_LIMIT, SessionLocks};
pub use types::{
    BackendCheck, LivenessInput, PromptReply, SendSpec, SessionLiveness, SessionPendingPrompt,
};
