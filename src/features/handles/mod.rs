//! One time friend names (`buccanet_protocol::handle`): a person's card sealed under a key a name
//! derives, kept under the id the same name derives until its first claim or its expiry. Nothing
//! names a device or a person.

pub mod repo;
pub mod service;

#[cfg(test)]
mod tests;
