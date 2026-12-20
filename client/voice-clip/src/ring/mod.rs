//! [`VoiceClipRingBuffer`]: live 60 s RAM ring + explicit report draft (x014f).

mod extract;
mod ingest;
mod lifecycle;

#[cfg(test)]
mod tests;

pub use lifecycle::VoiceClipRingBuffer;
