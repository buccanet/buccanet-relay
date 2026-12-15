//! Pure room rules, tested without a database.

use buccanet_protocol::api::RoomPolicy;

use crate::features::credentials::service::LIMITS;
/// Admin keys a room holds at most.
pub const ADMIN_KEYS_MAX: usize = 32;
/// Bytes of an Ed25519 or X25519 public key.
pub const KEY_BYTES: usize = 32;

pub fn validate_policy(policy: &RoomPolicy) -> Result<(), String> {
    policy.check()
}

/// A policy an admin sets on a room that exists: within the bounds, and with a seat for every
/// member the room holds.
pub fn validate_policy_change(policy: &RoomPolicy, member_count: i64) -> Result<(), String> {
    policy.check()?;
    if (policy.max_members as i64) < member_count {
        return Err(format!("This room holds {member_count} members already."));
    }
    Ok(())
}

/// One commit per epoch: anything framed for another epoch is stale.
pub fn epoch_matches(room_epoch: u64, message_epoch: u64) -> bool {
    room_epoch == message_epoch
}

pub fn has_room_for_one_more(member_count: i64, policy: &RoomPolicy) -> bool {
    member_count < policy.max_members as i64
}

/// How a join request reached the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestVia {
    Invite,
    Listing,
}

/// Join requests waiting in one room at most, by the way they came. Through a listing, as many
/// as the room has free seats, since no admin can let in more than that.
pub fn pending_cap(via: RequestVia, member_count: i64, policy: &RoomPolicy) -> u64 {
    match via {
        RequestVia::Invite => 100,
        RequestVia::Listing => (policy.max_members as i64 - member_count).max(0) as u64,
    }
}

/// Posts per device and minute in a room.
pub fn post_limit(listed: bool) -> u32 {
    if listed { LIMITS.post_listed } else { LIMITS.post }
}

#[cfg(test)]
mod tests {
    use buccanet_protocol::api::{AGENT_BURST_LIMIT, MAX_MEMBERS_LIMIT, NO_AGENT_BURST};

    use super::*;

    fn policy() -> RoomPolicy {
        RoomPolicy { approval: true, max_members: 3, agent_burst: 2 }
    }

    #[test]
    fn capacity_epochs_and_pace() {
        let p = policy();
        assert!(has_room_for_one_more(2, &p));
        assert!(!has_room_for_one_more(3, &p));
        assert!(epoch_matches(4, 4));
        assert!(!epoch_matches(5, 4));
        assert!(post_limit(true) < post_limit(false));
    }

    #[test]
    fn a_listing_holds_as_many_requests_as_free_seats() {
        let p = RoomPolicy { max_members: 200, ..policy() };
        assert_eq!(pending_cap(RequestVia::Listing, 1, &p), 199);
        assert_eq!(pending_cap(RequestVia::Listing, 200, &p), 0);
        assert_eq!(pending_cap(RequestVia::Invite, 200, &p), 100);
    }

    #[test]
    fn policy_bounds() {
        assert!(validate_policy(&policy()).is_ok());
        assert!(validate_policy(&RoomPolicy { max_members: 1, ..policy() }).is_err());
        assert!(validate_policy(&RoomPolicy { agent_burst: 0, ..policy() }).is_err());
        assert!(validate_policy(&RoomPolicy { agent_burst: AGENT_BURST_LIMIT + 1, ..policy() }).is_err());
        assert!(validate_policy(&RoomPolicy { agent_burst: NO_AGENT_BURST, ..policy() }).is_ok());
    }

    #[test]
    fn a_policy_change_keeps_a_seat_for_every_member() {
        assert!(validate_policy_change(&RoomPolicy { approval: false, ..policy() }, 3).is_ok());
        assert!(validate_policy_change(&RoomPolicy { max_members: 2, ..policy() }, 3).is_err());
        assert!(validate_policy_change(&RoomPolicy { max_members: MAX_MEMBERS_LIMIT + 1, ..policy() }, 3).is_err());
    }
}
