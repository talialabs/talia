//! Request ids and uuids, injected so tests can fix them.

use std::sync::atomic::{AtomicU64, Ordering};

/// Makes the ids the client puts on the wire and into copied transcripts.
pub trait Ids: Send + Sync {
    /// A control request id. The SDK's are up to 13 characters of base 36.
    fn request_id(&self) -> String;
    /// A version 4 UUID.
    fn uuid(&self) -> String;
}

/// Ids from the operating system's random source.
#[derive(Debug, Default)]
pub struct RandomIds {
    fallback: AtomicU64,
}

impl Ids for RandomIds {
    fn request_id(&self) -> String {
        const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let mut bytes = [0u8; 13];
        if getrandom::fill(&mut bytes).is_err() {
            // Ids only have to be unique within one process.
            return format!("talia{}", self.fallback.fetch_add(1, Ordering::Relaxed));
        }
        bytes
            .iter()
            .map(|byte| ALPHABET[usize::from(*byte) % ALPHABET.len()] as char)
            .collect()
    }

    fn uuid(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
}

/// `req-1`, `req-2`, … and uuids counting up, for tests and comparisons.
#[derive(Debug, Default)]
pub struct SequentialIds {
    requests: AtomicU64,
    uuids: AtomicU64,
}

impl Ids for SequentialIds {
    fn request_id(&self) -> String {
        format!("req-{}", self.requests.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn uuid(&self) -> String {
        format!(
            "00000000-0000-4000-8000-{:012}",
            self.uuids.fetch_add(1, Ordering::Relaxed) + 1
        )
    }
}
