//! Open streams and what they follow, in memory only: which connection follows which rooms is
//! never written anywhere, and is forgotten when the connection closes.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use buccanet_protocol::api::RequestStatus;
use buccanet_protocol::log::{LogEntry, StreamRecord};
use dashmap::DashMap;
use tokio::sync::mpsc;

/// Live streams one device may hold at once.
pub const STREAMS_PER_DEVICE: usize = 4;
/// Live streams the whole relay holds at once.
pub const STREAMS_TOTAL: usize = 20_000;
/// Records waiting for a slow stream; past it, the stream is closed and its client catches up.
const BACKLOG: usize = 1024;

/// A stream following one room in one epoch, with the hash of the epoch's token it showed: a
/// signal for that epoch is forwarded only when its sender shows the same token.
#[derive(Clone)]
struct Follower {
    stream_id: String,
    epoch: u64,
    access_hash: Vec<u8>,
}

struct OpenStream {
    device_id: String,
    sender: mpsc::Sender<StreamRecord>,
    rooms: Vec<String>,
    requests: Vec<String>,
    mailboxes: Vec<String>,
}

#[derive(Default)]
struct HubInner {
    streams: DashMap<String, OpenStream>,
    rooms: DashMap<String, Vec<Follower>>,
    requests: DashMap<String, Vec<String>>,
    mailboxes: DashMap<String, Vec<String>>,
    open: DashMap<String, usize>,
    total: AtomicUsize,
}

#[derive(Clone, Default)]
pub struct Hub {
    inner: Arc<HubInner>,
}

/// A stream's place in the hub, given back when the stream ends.
pub struct StreamSlot {
    hub: Hub,
    pub stream_id: String,
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        self.hub.close(&self.stream_id);
    }
}

impl Hub {
    /// Opens a stream for a device, unless it or the relay holds too many.
    pub fn open(&self, device_id: &str) -> Option<(StreamSlot, mpsc::Receiver<StreamRecord>)> {
        let inner = &self.inner;
        if inner.total.load(Ordering::SeqCst) >= STREAMS_TOTAL {
            return None;
        }
        {
            let mut count = inner.open.entry(device_id.to_string()).or_insert(0);
            if *count >= STREAMS_PER_DEVICE {
                return None;
            }
            *count += 1;
        }
        inner.total.fetch_add(1, Ordering::SeqCst);
        let stream_id = uuid::Uuid::new_v4().to_string();
        let (sender, receiver) = mpsc::channel(BACKLOG);
        let stream =
            OpenStream { device_id: device_id.to_string(), sender, rooms: Vec::new(), requests: Vec::new(), mailboxes: Vec::new() };
        inner.streams.insert(stream_id.clone(), stream);
        Some((StreamSlot { hub: self.clone(), stream_id }, receiver))
    }

    fn close(&self, stream_id: &str) {
        let inner = &self.inner;
        let Some((_, stream)) = inner.streams.remove(stream_id) else { return };
        for room_id in &stream.rooms {
            inner.rooms.remove_if_mut(room_id, |_, followers| {
                followers.retain(|follower| follower.stream_id != stream_id);
                followers.is_empty()
            });
        }
        for (index, keys) in [(&inner.requests, &stream.requests), (&inner.mailboxes, &stream.mailboxes)] {
            for key in keys {
                index.remove_if_mut(key, |_, streams| {
                    streams.retain(|id| id != stream_id);
                    streams.is_empty()
                });
            }
        }
        inner.total.fetch_sub(1, Ordering::SeqCst);
        inner.open.remove_if_mut(&stream.device_id, |_, count| {
            *count -= 1;
            *count == 0
        });
    }

    /// Closes every stream of a device, as when the device is deleted.
    pub fn close_device(&self, device_id: &str) {
        let streams: Vec<String> =
            self.inner.streams.iter().filter(|stream| stream.device_id == device_id).map(|stream| stream.key().clone()).collect();
        for stream_id in streams {
            self.close(&stream_id);
        }
    }

    /// True when the stream is open and belongs to the device.
    pub fn owns(&self, stream_id: &str, device_id: &str) -> bool {
        self.inner.streams.get(stream_id).is_some_and(|stream| stream.device_id == device_id)
    }

    /// Follows a room's entries of `epoch` on a stream, in place of an earlier epoch.
    pub fn follow_room(&self, stream_id: &str, room_id: &str, epoch: u64, access_hash: Vec<u8>) {
        let Some(mut stream) = self.inner.streams.get_mut(stream_id) else { return };
        if !stream.rooms.iter().any(|room| room == room_id) {
            stream.rooms.push(room_id.to_string());
        }
        let mut followers = self.inner.rooms.entry(room_id.to_string()).or_default();
        followers.retain(|follower| follower.stream_id != stream_id);
        followers.push(Follower { stream_id: stream_id.to_string(), epoch, access_hash });
    }

    /// Follows the letters of a mailbox whose owner showed its secret.
    pub fn follow_mailbox(&self, stream_id: &str, mailbox_id: &str) {
        let Some(mut stream) = self.inner.streams.get_mut(stream_id) else { return };
        if !stream.mailboxes.iter().any(|followed| followed == mailbox_id) {
            stream.mailboxes.push(mailbox_id.to_string());
            self.inner.mailboxes.entry(mailbox_id.to_string()).or_default().push(stream_id.to_string());
        }
    }

    /// Hands a new letter to the streams following its mailbox; one too far behind is closed and catches up.
    pub fn publish_letter(&self, mailbox_id: &str, record: StreamRecord) {
        let streams = match self.inner.mailboxes.get(mailbox_id) {
            Some(streams) => streams.clone(),
            None => return,
        };
        for stream_id in streams {
            self.send(&stream_id, record.clone());
        }
    }

    pub fn follow_request(&self, stream_id: &str, request_id: &str) {
        let Some(mut stream) = self.inner.streams.get_mut(stream_id) else { return };
        stream.requests.push(request_id.to_string());
        self.inner.requests.entry(request_id.to_string()).or_default().push(stream_id.to_string());
    }

    /// Sends a record to one stream; a stream too far behind is closed, and its client catches up.
    pub fn send(&self, stream_id: &str, record: StreamRecord) {
        let full = match self.inner.streams.get(stream_id) {
            Some(stream) => stream.sender.try_send(record).is_err(),
            None => false,
        };
        if full {
            self.close(stream_id);
        }
    }

    /// Offers a record a stream may miss: it is dropped when the stream is a quarter from full,
    /// so signals never close a stream that the room's entries still need.
    fn offer(&self, stream_id: &str, record: StreamRecord) {
        if let Some(stream) = self.inner.streams.get(stream_id)
            && stream.sender.capacity() > BACKLOG / 4
        {
            let _ = stream.sender.try_send(record);
        }
    }

    /// Hands a sealed signal to the streams following its room in its epoch, when one of them
    /// showed the token whose hash the sender proves. Nothing is kept: a member offline misses it.
    pub fn publish_signal(&self, room_id: &str, epoch: u64, access_hash: &[u8], sealed: Vec<u8>) {
        let followers: Vec<String> = match self.inner.rooms.get(room_id) {
            Some(followers) => {
                let of_epoch: Vec<&Follower> = followers.iter().filter(|follower| follower.epoch == epoch).collect();
                if !of_epoch.iter().any(|follower| follower.access_hash == access_hash) {
                    return;
                }
                of_epoch.iter().map(|follower| follower.stream_id.clone()).collect()
            }
            None => return,
        };
        for stream_id in followers {
            self.offer(&stream_id, StreamRecord::Signal { room_id: room_id.to_string(), epoch, sealed: sealed.clone() });
        }
    }

    /// Hands a new entry to the streams following its room in its epoch.
    pub fn publish_entry(&self, room_id: &str, entry: LogEntry) {
        let followers: Vec<String> = match self.inner.rooms.get(room_id) {
            Some(followers) => followers.iter().filter(|follower| follower.epoch == entry.epoch).map(|f| f.stream_id.clone()).collect(),
            None => return,
        };
        for stream_id in followers {
            self.send(&stream_id, StreamRecord::Entry { room_id: room_id.to_string(), entry: entry.clone() });
        }
    }

    pub fn publish_request(&self, request_id: &str, status: RequestStatus) {
        let streams = match self.inner.requests.get(request_id) {
            Some(streams) => streams.clone(),
            None => return,
        };
        for stream_id in streams {
            self.send(&stream_id, StreamRecord::Request { request_id: request_id.to_string(), status: status.clone() });
        }
    }
}

#[cfg(test)]
mod tests {
    use buccanet_protocol::log::LogBody;

    use super::*;

    fn entry(seq: u64, epoch: u64) -> LogEntry {
        LogEntry { seq, epoch, body: LogBody::RequestArrived { request_id: "r".into() } }
    }

    #[test]
    fn a_stream_gets_its_rooms_entries_of_its_epoch_and_forgets_them_when_closed() {
        let hub = Hub::default();
        let (slot, mut receiver) = hub.open("dev").unwrap();
        hub.follow_room(&slot.stream_id, "room", 2, vec![2]);
        hub.publish_entry("room", entry(5, 1));
        hub.publish_entry("room", entry(6, 2));
        hub.publish_entry("other", entry(7, 2));
        let record = receiver.try_recv().unwrap();
        assert!(matches!(record, StreamRecord::Entry { entry, .. } if entry.seq == 6));
        assert!(receiver.try_recv().is_err());
        assert!(hub.owns(&slot.stream_id, "dev") && !hub.owns(&slot.stream_id, "eve"));
        drop(slot);
        assert!(hub.inner.rooms.is_empty() && hub.inner.streams.is_empty() && hub.inner.open.is_empty());
    }

    #[test]
    fn a_signal_reaches_its_epoch_with_its_token_and_never_closes_a_stream() {
        let hub = Hub::default();
        let (slot, mut receiver) = hub.open("dev").unwrap();
        hub.follow_room(&slot.stream_id, "room", 2, vec![2]);
        hub.publish_signal("room", 2, &[9], vec![1]);
        hub.publish_signal("room", 1, &[2], vec![1]);
        assert!(receiver.try_recv().is_err(), "a wrong token or epoch reaches nobody");
        hub.publish_signal("room", 2, &[2], vec![1]);
        assert!(matches!(receiver.try_recv().unwrap(), StreamRecord::Signal { epoch: 2, .. }));
        for _ in 0..BACKLOG * 2 {
            hub.publish_signal("room", 2, &[2], vec![1]);
        }
        assert!(hub.owns(&slot.stream_id, "dev"), "a flood of signals leaves the stream open");
        hub.publish_entry("room", entry(8, 2));
        let mut last = None;
        while let Ok(record) = receiver.try_recv() {
            last = Some(record);
        }
        assert!(matches!(last, Some(StreamRecord::Entry { .. })), "entries still get through");
    }

    #[test]
    fn a_letter_reaches_the_streams_of_its_mailbox_until_they_close() {
        let hub = Hub::default();
        let (slot, mut receiver) = hub.open("dev").unwrap();
        hub.follow_mailbox(&slot.stream_id, "box");
        hub.follow_mailbox(&slot.stream_id, "box");
        let letter = |id: &str| StreamRecord::Letter { mailbox_id: vec![1], letter_id: id.into(), sealed: vec![2] };
        hub.publish_letter("box", letter("a"));
        hub.publish_letter("other", letter("b"));
        assert!(matches!(receiver.try_recv().unwrap(), StreamRecord::Letter { letter_id, .. } if letter_id == "a"));
        assert!(receiver.try_recv().is_err(), "a mailbox followed twice gives each letter once");
        drop(slot);
        assert!(hub.inner.mailboxes.is_empty());
    }

    #[test]
    fn a_device_holds_a_few_streams_at_most() {
        let hub = Hub::default();
        let slots: Vec<_> = (0..STREAMS_PER_DEVICE).map(|_| hub.open("dev").unwrap()).collect();
        assert!(hub.open("dev").is_none());
        drop(slots);
        assert!(hub.open("dev").is_some());
    }
}
