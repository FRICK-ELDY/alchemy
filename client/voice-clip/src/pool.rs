//! Payload buffer pool (x014f). Crate-private: one guarantee unit — recycled, size-classed
//! buffers so steady-state ingest does not allocate, and evicted audio is wiped before reuse.

use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

/// Buffer capacities, ascending. A payload **always** uses the smallest class that fits (Opus
/// 24 kbps / 20 ms is about 60 bytes -> 64; 64 kbps about 160 -> 192), so the capacity charged to
/// the byte caps stays within one class step of the payload and a stream's accounting cannot be
/// inflated through the pool by another stream. The last class is the wire maximum.
pub(crate) const CLASS_CAPS: [usize; 6] = [64, 128, 192, 256, 512, MAX_AUDIO_PAYLOAD_BYTES];
/// Idle buffers kept per class: at most 32 x (64+128+192+256+512+1275) = 77,664 bytes (about
/// 76 KiB) in total (not part of the byte caps).
const SPARE_PER_CLASS: usize = 32;

pub(crate) struct BufferPool {
    spare: [Vec<Vec<u8>>; CLASS_CAPS.len()],
}

impl BufferPool {
    pub fn new() -> Self {
        Self {
            // Pre-sized so that pushing a recycled buffer never reallocates the pool itself.
            spare: std::array::from_fn(|_| Vec::with_capacity(SPARE_PER_CLASS)),
        }
    }

    /// An empty buffer with capacity for `len` bytes: a recycled one of exactly the smallest
    /// fitting class, else a fresh allocation of that class. Never a larger class: handing out an
    /// oversized idle buffer would charge (and keep circulating) a bigger capacity than the
    /// payload needs, letting one stream's burst degrade another's retention.
    /// `len` must not exceed [`MAX_AUDIO_PAYLOAD_BYTES`] (the caller checks).
    pub fn take(&mut self, len: usize) -> Vec<u8> {
        let class = CLASS_CAPS
            .iter()
            .position(|&cap| cap >= len)
            .unwrap_or(CLASS_CAPS.len() - 1);
        self.spare[class]
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(CLASS_CAPS[class]))
    }

    /// Wipe `buf` (best-effort; see `ClipDraft::wipe`) and keep it for reuse when its class has
    /// room; otherwise free it.
    pub fn recycle(&mut self, mut buf: Vec<u8>) {
        buf.fill(0);
        buf.clear();
        let Some(class) = CLASS_CAPS.iter().rposition(|&cap| cap <= buf.capacity()) else {
            return;
        };
        if self.spare[class].len() < SPARE_PER_CLASS {
            self.spare[class].push(buf);
        }
    }

    /// Free every idle buffer.
    pub fn clear(&mut self) {
        for class in &mut self.spare {
            class.clear();
        }
    }
}
