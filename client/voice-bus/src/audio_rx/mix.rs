//! 20 ms playback frame mix across active remote peers on [`RxPipeline`].

use std::time::Instant;

use alchemy_audio_core::mixer::{PeerFrame, PeerMixParams};
use alchemy_audio_core::spatial::SpatialGains;

use crate::audio_env::VoiceEnv;

use super::pipeline::{RxPipeline, MAX_PEERS};

/// Centered, full-distance gains: stereo placement / distance rolloff are not applied yet; only
/// the personal-space shield (x0152) shapes the per-peer gain.
const CENTER: SpatialGains = SpatialGains {
    distance_m: 0.0,
    distance_gain: 1.0,
    left: std::f32::consts::FRAC_1_SQRT_2,
    right: std::f32::consts::FRAC_1_SQRT_2,
};

impl RxPipeline {
    /// Pop one frame from every peer and mix them into `out_l` / `out_r`. Returns whether any
    /// peer stream exists (the caller plays the result only then).
    ///
    /// Silence state is read per peer **here**, so mute / block / range changes reach the final
    /// mix even when the peer's frames were already buffered.
    pub fn mix_frame(
        &mut self,
        env: &dyn VoiceEnv,
        master_volume: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) -> bool {
        let control = env.control();
        let mut any = false;
        let mut failed: [bool; MAX_PEERS] = [false; MAX_PEERS];
        for (slot, entry) in self.streams.iter_mut().enumerate() {
            let Some(st) = entry.as_mut() else {
                continue;
            };
            any = true;
            let a = control.peer_audibility(&st.sub);
            if st.seen_flush != a.flush_epoch {
                st.seen_flush = a.flush_epoch;
                st.window.close();
                self.playback_flush = true;
                if st.receiver.flush().is_err() {
                    failed[slot] = true;
                    st.audible = false;
                    continue;
                }
            }
            if a.silenced {
                st.audible = false;
                continue;
            }
            st.receiver.pop_frame(&mut st.pcm);
            st.audible = true;
        }
        for (slot, f) in failed.iter().enumerate() {
            if *f {
                self.release(slot);
            }
        }

        let mut frames = std::mem::take(&mut self.frames_buf);
        let result = {
            let mut view: Vec<PeerFrame<'_>> = frames;
            view.clear();
            let now = Instant::now();
            for (slot, entry) in self.streams.iter().enumerate() {
                let Some(st) = entry.as_ref() else {
                    continue;
                };
                // Personal-space shield (x0152): friend status, viewer tier and distance are read
                // **per tick**, so a peer walking up to the listener (or a friend answer
                // expiring) changes the very next frame; the mixer ramps the gain.
                let shield_gain = if st.audible {
                    control
                        .peer_shield(&st.sub, env.peer_distance_m(&st.sub), now)
                        .voice_gain
                } else {
                    1.0
                };
                let user_volume = control.peer_user_volume(&st.sub);
                if st.audible {
                    let level = alchemy_audio_core::speaking::analyze_pcm_level(&st.pcm);
                    if level.speaking {
                        control.note_peer_level(&st.sub, level, now);
                    } else {
                        control.clear_peer_level(&st.sub);
                    }
                }
                view.push(PeerFrame {
                    slot,
                    samples: if st.audible { &st.pcm } else { &[] },
                    params: PeerMixParams {
                        user_volume,
                        spatial: CENTER,
                        shield_gain,
                        muted: !st.audible,
                    },
                });
            }
            let r = self.mixer.mix_frame(&view, master_volume, out_l, out_r);
            frames = recycle(view);
            r
        };
        self.frames_buf = frames;
        if result.is_err() {
            out_l.fill(0.0);
            out_r.fill(0.0);
        }
        any
    }
}

/// Empty `v` and hand its allocation back with a `'static` lifetime (the vector holds no
/// elements, so nothing can dangle; the in-place collect reuses the buffer).
fn recycle(mut v: Vec<PeerFrame<'_>>) -> Vec<PeerFrame<'static>> {
    v.clear();
    v.into_iter()
        .map(|_| -> PeerFrame<'static> { unreachable!("vector is empty") })
        .collect()
}
