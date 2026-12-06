//! Reports a device files against a person (`buccanet_protocol::report`): stored for 180 days
//! with the reporter's device id, and sent by email to the operator, who acts on each within a
//! day. The relay reads no room, so a report holds only what the reporter chose to disclose.

pub mod email;
pub mod repo;
pub mod service;
