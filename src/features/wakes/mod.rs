//! Wake handles: what lets the push gateway wake a device whose app is closed, sealed so the
//! relay cannot read the push token or tie two handles of one device together.

pub mod gateway;
pub mod repo;
pub mod service;

#[cfg(test)]
mod tests;
