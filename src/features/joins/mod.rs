//! Invites and join requests. A request is sealed to the room's admins: the relay stores it,
//! counts it and hands its decision to the requester, without reading who asks.

pub mod invites;
pub mod repo;
pub mod requests;
