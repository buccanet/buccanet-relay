//! Day credentials: issued once or twice a day to a device, presented anonymously to post, to
//! ask to join and to create rooms. The relay keeps which device took a credential on which day,
//! and the tags presentations spent in each context, never a link between the two.

pub mod repo;
pub mod service;
