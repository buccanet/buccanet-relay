//! Public listings: a slug that names a room anyone may ask to join without an invite. The slug
//! belongs to the key that first listed it, so its owner can move it to a fresh room; every join
//! still waits for a room admin, sealed to the room's admins like any request.

pub mod repo;
pub mod service;
