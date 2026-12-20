use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alchemy_protocol::audio_wire::{sign_audio_frame, AudioStreamCtx};
use alchemy_protocol::wire_crypto::generate_signing_key;
use alchemy_protocol::{AudioCodec, AudioFrame};
use alchemy_voice_clip::{Origin, VoiceClipConfig, VoiceClipRingBuffer};

use super::super::report_api::{Receipt, SubmitFailure};
use super::flow::mint_request_id;
use super::send_snapshot::{display_dest, UNFROZEN_NOTICE};
use super::*;

const ROOM: &str = "room-a";

struct Rig {
    flow: Arc<ReportFlow>,
    ring: Arc<Mutex<VoiceClipRingBuffer>>,
    t0: Instant,
}

fn rig() -> Rig {
    let ring = Arc::new(Mutex::new(VoiceClipRingBuffer::new(
        VoiceClipConfig::default(),
    )));
    ring.lock().unwrap().set_room(ROOM).unwrap();
    Rig {
        flow: Arc::new(ReportFlow::new(Arc::clone(&ring))),
        ring,
        t0: Instant::now(),
    }
}

/// Feed `n` signed 20 ms frames of `sub` (received) or the local user (sent).
fn feed(r: &Rig, sub: &str, origin: Origin, n: u64) {
    let key = generate_signing_key();
    let pk = key.verifying_key().to_bytes();
    let ctx = AudioStreamCtx {
        room_id: ROOM,
        sender_sub: sub,
        session_pub: &pk,
        epoch: 1,
    };
    let mut ring = r.ring.lock().unwrap();
    for seq in 0..n {
        let mut f = AudioFrame {
            seq,
            capture_tick: seq,
            timestamp_ms: 0,
            codec: AudioCodec::Opus as i32,
            payload: vec![7; 60],
            sig: Vec::new(),
        };
        sign_audio_frame(&key, ROOM, sub, 1, &mut f).unwrap();
        ring.push_frame(
            origin,
            &ctx,
            &f.view(),
            r.t0 + Duration::from_millis(seq * 20),
        )
        .unwrap();
    }
}

fn bob() -> Target {
    Target {
        room_id: ROOM.into(),
        sub: "bob".into(),
    }
}

fn at(r: &Rig, ms: u64) -> Instant {
    r.t0 + Duration::from_millis(ms)
}

fn step(r: &Rig, now: Instant) -> StepView {
    r.flow
        .snapshot("http://w/", now)
        .modal
        .expect("dialog")
        .step
}

fn to_confirm(r: &Rig, now: Instant) {
    r.flow.open(Some(bob()), now);
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(now).unwrap();
}

#[test]
fn open_does_not_send_anything_and_review_needs_a_reason() {
    let r = rig();
    let now = at(&r, 1_000);
    r.flow.open(Some(bob()), now);
    assert_eq!(step(&r, now), StepView::Details);
    assert_eq!(r.flow.review(now), Err(Refused::NeedReason));
    // Nothing can be sent before Confirm.
    assert!(matches!(
        r.flow.begin_send("http://w".into(), "t".into()),
        Err(Refused::WrongStep)
    ));
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(now).unwrap();
    assert_eq!(step(&r, now), StepView::Confirm);
}

#[test]
fn picker_flow_selects_a_recent_participant() {
    let r = rig();
    let now = at(&r, 0);
    r.flow
        .note_presence(ROOM, ["bob", "carol"].into_iter(), now);
    r.flow.open(None, now);
    assert_eq!(step(&r, now), StepView::Pick);
    let snap = r.flow.snapshot("w", now).modal.unwrap();
    assert_eq!(snap.rows.len(), 2);
    r.flow.select_target(bob()).unwrap();
    assert_eq!(step(&r, now), StepView::Details);
    assert_eq!(r.flow.select_target(bob()), Err(Refused::WrongStep));
}

#[test]
fn confirm_freezes_the_target_voice_only_by_default() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    feed(&r, "me_sub", Origin::Sent, 30);
    let now = at(&r, 1_200);
    to_confirm(&r, now);
    let v = r.flow.snapshot("w", now).modal.unwrap();
    let f = v.frozen.expect("frozen");
    assert_eq!(f.source, ClipSource::Live);
    assert_eq!(f.target_frames, 50);
    assert_eq!(f.own_frames, 0, "own voice is off by default");
    assert!(f.bytes > 0);
    assert!(!v.include_own);
}

#[test]
fn own_voice_is_a_separate_explicit_choice_and_needs_the_target_attached() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    feed(&r, "me_sub", Origin::Sent, 30);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    assert!(r.flow.snapshot("w", now).modal.unwrap().own_selectable);
    r.flow.toggle_include_own(now).unwrap();
    assert!(r.flow.snapshot("w", now).modal.unwrap().include_own);
    // Detaching the target's voice also drops the own voice.
    r.flow.toggle_attach_target().unwrap();
    let v = r.flow.snapshot("w", now).modal.unwrap();
    assert!(!v.attach_target && !v.include_own);
    r.flow.toggle_include_own(now).unwrap();
    assert!(
        !r.flow.snapshot("w", now).modal.unwrap().include_own,
        "cannot attach own voice alone"
    );
    r.flow.toggle_attach_target().unwrap();
    r.flow.toggle_include_own(now).unwrap();
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(now).unwrap();
    let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
    assert_eq!((f.target_frames, f.own_frames), (50, 30));
}

#[test]
fn no_audio_held_freezes_an_empty_attachment_and_the_report_still_goes() {
    let r = rig();
    let now = at(&r, 1_000);
    to_confirm(&r, now);
    let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
    assert_eq!((f.source, f.bytes), (ClipSource::None, 0));
    assert!(r.flow.begin_send("http://w".into(), "t".into()).is_ok());
}

#[test]
fn detaching_the_target_voice_sends_without_audio_even_when_audio_is_held() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.toggle_attach_target().unwrap();
    r.flow.set_reason(Reason::GroomingMinor).unwrap();
    r.flow.review(now).unwrap();
    let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
    assert_eq!((f.source, f.bytes), (ClipSource::None, 0));
}

#[test]
fn the_target_leaving_still_allows_a_report_from_the_live_ring_and_metadata() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    r.flow
        .note_presence(ROOM, ["bob"].into_iter(), at(&r, 1_000));
    // Bob leaves: Presence no longer lists him, the ring still holds his last seconds.
    r.flow
        .note_presence(ROOM, std::iter::empty(), at(&r, 2_000));
    let rows = r.flow.recent_rows();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].present);
    let now = at(&r, 3_000);
    r.flow.open(Some(bob()), now);
    let v = r.flow.snapshot("w", now).modal.unwrap();
    assert!(!v.target_present);
    assert_eq!(v.avail.source, ClipSource::Live);
}

#[test]
fn leaving_without_a_draft_leaves_a_report_without_audio_from_metadata() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    r.flow
        .note_presence(ROOM, ["bob"].into_iter(), at(&r, 1_000));
    // Production Leave: ring cleared + room unbound, presence marked absent.
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    let now = at(&r, 5_000);
    r.flow.open(None, now);
    let rows = r.flow.recent_rows();
    assert_eq!(
        rows,
        vec![RecentRow {
            room_id: ROOM.into(),
            sub: "bob".into(),
            present: false
        }]
    );
    r.flow.select_target(bob()).unwrap();
    r.flow.set_reason(Reason::ExtortionCrime).unwrap();
    r.flow.review(now).unwrap();
    let v = r.flow.snapshot("w", now).modal.unwrap();
    assert_eq!(v.avail.source, ClipSource::None);
    assert_eq!(v.frozen.unwrap().bytes, 0);
    assert!(!v.in_room);
    assert!(r.flow.begin_send("http://w".into(), "t".into()).is_ok());
}

#[test]
fn keep_and_leave_holds_the_draft_for_a_later_report_then_it_expires() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    assert!(r.flow.snapshot("w", now).modal.is_none(), "dialog closed");
    let entry = r.flow.snapshot("w", now).entry;
    assert_eq!(entry.draft.as_ref().map(|d| d.0.as_str()), Some("bob"));
    // Leave: the live ring is gone, the draft stays.
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    let later = at(&r, 60_000);
    r.flow.open(Some(bob()), later);
    let v = r.flow.snapshot("w", later).modal.unwrap();
    assert_eq!(v.avail.source, ClipSource::Draft);
    assert_eq!(v.avail.target_frames, 50);
    assert!(v.draft_secs.is_some() && !v.in_room);
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(later).unwrap();
    let f = r.flow.snapshot("w", later).modal.unwrap().frozen.unwrap();
    assert_eq!((f.source, f.target_frames), (ClipSource::Draft, 50));
    r.flow.close();

    // Past the TTL: no audio, metadata-only report.
    let expired = at(&r, 1_200) + alchemy_voice_clip::DRAFT_TTL_CEILING + Duration::from_secs(1);
    r.flow.open(Some(bob()), expired);
    let v = r.flow.snapshot("w", expired).modal.unwrap();
    assert_eq!(v.avail.source, ClipSource::None);
    assert_eq!(v.draft_secs, None);
    assert_eq!(r.flow.snapshot("w", expired).entry.draft, None);
}

#[test]
fn keep_replaces_an_earlier_draft_and_refuses_when_nothing_is_held() {
    let r = rig();
    let now = at(&r, 1_000);
    r.flow.open(Some(bob()), now);
    assert_eq!(r.flow.keep_draft(now), Err(Refused::NothingToKeep));
    r.flow.close();
    feed(&r, "bob", Origin::Received, 10);
    feed(&r, "carol", Origin::Received, 20);
    let now = at(&r, 1_000);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.flow.open(
        Some(Target {
            room_id: ROOM.into(),
            sub: "carol".into(),
        }),
        now,
    );
    r.flow.keep_draft(now).unwrap();
    let entry = r.flow.snapshot("w", now).entry;
    assert_eq!(entry.draft.map(|d| d.0), Some("carol".to_owned()));
}

#[test]
fn a_draft_with_own_audio_can_be_stripped_of_it_at_confirm() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    feed(&r, "me_sub", Origin::Sent, 30);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.toggle_include_own(now).unwrap();
    r.flow.keep_draft(now).unwrap();
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    r.flow.open(Some(bob()), now);
    // Draft contains own audio, the dialog starts with own off: switching on is allowed.
    assert!(r.flow.snapshot("w", now).modal.unwrap().own_selectable);
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(now).unwrap();
    let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
    assert_eq!((f.target_frames, f.own_frames), (50, 0), "own stays off");
}

#[test]
fn retry_reuses_the_frozen_bytes_and_request_id_and_success_releases_the_draft() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.ring.lock().unwrap().leave_room();
    r.flow.open(Some(bob()), now);
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(now).unwrap();

    let first = r.flow.begin_send("http://w".into(), "t".into()).unwrap();
    // A double click while sending does not start a second send.
    assert!(matches!(
        r.flow.begin_send("http://w".into(), "t".into()),
        Err(Refused::WrongStep)
    ));
    r.flow.finish(
        first.attempt,
        first.used_draft,
        Err(SubmitFailure {
            retryable: true,
            summary: "down".into(),
        }),
    );
    assert!(matches!(
        step(&r, now),
        StepView::Failed {
            retryable: true,
            ..
        }
    ));
    assert!(
        r.flow.snapshot("w", now).entry.draft.is_some(),
        "a failed send keeps the draft"
    );
    let second = r.flow.begin_send("http://w".into(), "t2".into()).unwrap();
    assert_eq!(first.request_id(), second.request_id());
    assert!(Arc::ptr_eq(&first.body, &second.body), "same bytes");

    r.flow.finish(
        second.attempt,
        second.used_draft,
        Ok(Receipt {
            report_id: Some("r".into()),
            has_clip: true,
            integrity: None,
        }),
    );
    assert!(matches!(
        step(&r, now),
        StepView::Done { has_clip: true, .. }
    ));
    assert_eq!(r.flow.snapshot("w", now).entry.draft, None);
    assert!(!r.ring.lock().unwrap().has_draft(now));
}

#[test]
fn a_stale_result_never_lands_on_a_newer_attempt() {
    let r = rig();
    let now = at(&r, 1_000);
    to_confirm(&r, now);
    let first = r.flow.begin_send("w".into(), "t".into()).unwrap();
    r.flow.finish(
        first.attempt,
        None,
        Err(SubmitFailure {
            retryable: true,
            summary: "x".into(),
        }),
    );
    let second = r.flow.begin_send("w".into(), "t".into()).unwrap();
    // The first worker reports again late: ignored.
    r.flow.finish(
        first.attempt,
        None,
        Err(SubmitFailure {
            retryable: false,
            summary: "late".into(),
        }),
    );
    assert_eq!(step(&r, now), StepView::Sending);
    assert_eq!(second.attempt, first.attempt + 1);
}

#[test]
fn a_final_failure_offers_no_retry_and_back_mints_a_new_request_id() {
    let r = rig();
    let now = at(&r, 1_000);
    to_confirm(&r, now);
    let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
    let first_id = job.request_id().to_owned();
    r.flow.finish(
        job.attempt,
        None,
        Err(SubmitFailure {
            retryable: false,
            summary: "no".into(),
        }),
    );
    assert!(r.flow.begin_send("w".into(), "t".into()).is_err(), "final");
    r.flow.back().unwrap();
    assert_eq!(step(&r, now), StepView::Details);
    r.flow.review(now).unwrap();
    let again = r.flow.begin_send("w".into(), "t".into()).unwrap();
    assert_ne!(first_id, again.request_id());
}

#[test]
fn closing_while_sending_still_releases_the_draft_on_success() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 20);
    let now = at(&r, 500);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.flow.open(Some(bob()), now);
    r.flow.set_reason(Reason::Harassment).unwrap();
    r.flow.review(now).unwrap();
    let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
    r.flow.close();
    r.flow.finish(
        job.attempt,
        job.used_draft,
        Ok(Receipt {
            report_id: None,
            has_clip: true,
            integrity: None,
        }),
    );
    assert!(r.flow.snapshot("w", now).modal.is_none());
    assert!(!r.ring.lock().unwrap().has_draft(now));
}

#[test]
fn the_periodic_pull_frees_an_expired_draft_after_leave() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    assert!(r.flow.snapshot("w", now).entry.draft.is_some());
    assert!(r.ring.lock().unwrap().draft_in_memory());
    let late = now + Duration::from_secs(6 * 60);
    // Only the UI pull runs here (the audio threads that normally prune are gone).
    assert_eq!(r.flow.snapshot("w", late).entry.draft, None);
    // Freed, not merely hidden.
    assert!(!r.ring.lock().unwrap().draft_in_memory());
}

#[test]
fn leaving_drops_a_frozen_live_copy_but_keeps_a_frozen_draft_until_it_expires() {
    // Live freeze at Confirm, then the room is left (kick / host end): back to Details.
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    to_confirm(&r, now);
    let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
    assert_eq!(f.source, ClipSource::Live);
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    let v = r.flow.snapshot("w", now).modal.unwrap();
    assert_eq!(v.step, StepView::Details, "the live copy is not kept");
    assert!(v.frozen.is_none());
    assert_eq!(
        v.notice.as_deref(),
        Some(UNFROZEN_NOTICE),
        "the user is told why"
    );
    assert!(matches!(
        r.flow.begin_send("w".into(), "t".into()),
        Err(Refused::WrongStep)
    ));
    // Reviewing again clears the notice (and now freezes "no audio").
    r.flow.review(now).unwrap();
    let v = r.flow.snapshot("w", now).modal.unwrap();
    assert_eq!(v.notice, None);
    assert_eq!(v.frozen.map(|f| f.source), Some(ClipSource::None));

    // A kept draft frozen at Confirm survives the leave, but not its own expiry.
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    to_confirm(&r, now);
    assert_eq!(step(&r, now), StepView::Confirm);
    let late = now + Duration::from_secs(6 * 60);
    let v = r.flow.snapshot("w", late).modal.unwrap();
    assert_eq!(
        v.step,
        StepView::Details,
        "the expired draft takes its copy along"
    );
    assert!(v.frozen.is_none());
}

#[test]
fn the_destination_never_shows_credentials_or_a_query() {
    assert_eq!(display_dest("https://world.test/"), "https://world.test");
    assert_eq!(
        display_dest("https://user:secret@world.test:8443/api/?token=abc#x"),
        "https://world.test:8443/api"
    );
    assert_eq!(display_dest("http://w"), "http://w");
    assert_eq!(
        display_dest("user:secret@world.test/api"),
        "world.test/api",
        "also without a scheme"
    );
    // Userinfo is never located structurally: odd characters in it must not leak a prefix.
    for odd in [
        "//user:pass@host/api",
        "user:pa/ss@host",
        "https://u:p?x#y@host",
        "https://u:p://x@host",
    ] {
        let shown = display_dest(odd);
        assert!(
            !shown.contains("user") && !shown.contains("pa/ss") && !shown.contains("u:p"),
            "{odd} -> {shown}"
        );
        assert!(shown.contains("host"), "{odd} -> {shown}");
    }
}

#[test]
fn a_live_copy_does_not_survive_a_leave_that_happened_while_it_was_sending() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    to_confirm(&r, now);
    let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
    // Kicked mid-send: nothing to unfreeze yet (the bytes are in flight).
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    assert_eq!(step(&r, now), StepView::Sending);
    // The send then fails: the copy of the room we are no longer in goes with it.
    job.abort(
        &r.flow,
        SubmitFailure {
            retryable: true,
            summary: "down".into(),
        },
    );
    let v = r.flow.snapshot("w", now).modal.unwrap();
    assert_eq!(v.step, StepView::Details);
    assert!(v.frozen.is_none());
    assert!(matches!(
        r.flow.begin_send("w".into(), "t".into()),
        Err(Refused::WrongStep)
    ));
}

#[test]
fn a_retry_that_beats_the_pull_still_cannot_send_a_stale_live_copy() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    to_confirm(&r, now);
    let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    job.abort(
        &r.flow,
        SubmitFailure {
            retryable: true,
            summary: "down".into(),
        },
    );
    // No snapshot in between: begin_send itself refuses.
    assert!(matches!(
        r.flow.begin_send("w".into(), "t".into()),
        Err(Refused::WrongStep)
    ));
}

#[test]
fn a_presence_read_before_a_leave_does_not_mark_the_old_room_present_again() {
    let r = rig();
    r.flow.note_presence(ROOM, ["bob"].into_iter(), at(&r, 0));
    let epoch = r.flow.room_epoch();
    r.flow.on_room_left();
    // The peer list read at `epoch` arrives after the Leave.
    r.flow
        .note_presence_at(epoch, ROOM, ["bob"].into_iter(), at(&r, 10));
    let rows = r.flow.recent_rows();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].present, "stale Presence is dropped");
    // A fresh read after the Leave is accepted again.
    r.flow.note_presence(ROOM, ["bob"].into_iter(), at(&r, 20));
    assert!(r.flow.recent_rows()[0].present);
}

#[test]
fn a_draft_the_ring_already_freed_cannot_be_sent_before_the_next_pull() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.ring.lock().unwrap().leave_room();
    r.flow.on_room_left();
    to_confirm(&r, now);
    assert_eq!(step(&r, now), StepView::Confirm);
    // The ring frees the expired draft on its own clock (e.g. housekeeping on ingest).
    r.ring
        .lock()
        .unwrap()
        .prune(now + Duration::from_secs(6 * 60));
    assert!(matches!(
        r.flow.begin_send("w".into(), "t".into()),
        Err(Refused::WrongStep)
    ));
    assert_eq!(step(&r, now), StepView::Details);
}

#[test]
fn a_failed_keep_does_not_cost_an_earlier_draft() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    // Someone with no audio in the ring: nothing to keep, the old draft stays.
    let carol = Target {
        room_id: ROOM.into(),
        sub: "carol".into(),
    };
    r.flow.open(Some(carol), now);
    assert_eq!(r.flow.keep_draft(now), Err(Refused::NothingToKeep));
    assert!(r.flow.snapshot("w", now).entry.draft.is_some());
    assert!(r.ring.lock().unwrap().has_draft(now));
}

#[test]
fn a_late_result_of_a_closed_session_never_lands_on_the_next_one() {
    let r = rig();
    let now = at(&r, 1_000);
    to_confirm(&r, now);
    let old = r.flow.begin_send("w".into(), "t".into()).unwrap();
    r.flow.close();
    to_confirm(&r, now);
    let new = r.flow.begin_send("w".into(), "t".into()).unwrap();
    assert_ne!(old.attempt, new.attempt, "attempts outlive sessions");
    r.flow.finish(
        old.attempt,
        old.used_draft,
        Ok(Receipt {
            report_id: None,
            has_clip: false,
            integrity: None,
        }),
    );
    assert_eq!(
        step(&r, now),
        StepView::Sending,
        "the new send is untouched"
    );
}

#[test]
fn a_late_success_releases_only_the_draft_its_send_used() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 50);
    let now = at(&r, 1_200);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.ring.lock().unwrap().leave_room();
    to_confirm(&r, now);
    let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
    assert!(job.used_draft.is_some());
    r.flow.close();
    // A newer draft is kept while the first send is still in flight.
    r.ring.lock().unwrap().set_room(ROOM).unwrap();
    feed(&r, "bob", Origin::Received, 50);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.flow.finish(
        job.attempt,
        job.used_draft,
        Ok(Receipt {
            report_id: None,
            has_clip: true,
            integrity: None,
        }),
    );
    assert!(
        r.flow.snapshot("w", now).entry.draft.is_some(),
        "the newer draft stays"
    );
    assert!(r.ring.lock().unwrap().has_draft(now));
}

#[test]
fn request_ids_satisfy_the_server_charset_and_are_unique() {
    let t = bob();
    let a = mint_request_id(&t, 1);
    let b = mint_request_id(&t, 2);
    assert_ne!(a, b);
    for id in [&a, &b] {
        assert!((8..=64).contains(&id.len()));
        assert!(id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')));
    }
}

#[test]
fn recent_participants_are_bounded_and_evict_those_who_left_first() {
    let r = rig();
    let subs: Vec<String> = (0..MAX_RECENT + 8).map(|i| format!("p{i}")).collect();
    for (i, s) in subs.iter().enumerate() {
        r.flow
            .note_presence(ROOM, [s.as_str()].into_iter(), at(&r, i as u64));
    }
    assert_eq!(r.flow.snapshot("w", at(&r, 0)).entry.recents, MAX_RECENT);
    // Everyone listed at once is also bounded, and the newest are the ones kept.
    let all: Vec<&str> = subs.iter().map(String::as_str).collect();
    r.flow.note_presence(ROOM, all.into_iter(), at(&r, 1_000));
    assert_eq!(r.flow.snapshot("w", at(&r, 0)).entry.recents, MAX_RECENT);
    assert_eq!(r.flow.recent_rows().len(), MAX_RECENT);
}

#[test]
fn a_full_30_person_room_keeps_everyone_who_leaves_and_the_picker_pages_to_them() {
    let r = rig();
    let subs: Vec<String> = (0..30).map(|i| format!("p{i:02}")).collect();
    let all = || subs.iter().map(String::as_str);
    r.flow.note_presence(ROOM, all(), at(&r, 0));
    // p00 leaves first; the other 29 are still in the room and hide it on page one.
    r.flow
        .note_presence(ROOM, all().filter(|s| *s != "p00"), at(&r, 100));
    assert_eq!(r.flow.recent_rows().len(), 30, "nobody was evicted");

    r.flow.open(None, at(&r, 200));
    let v = r.flow.snapshot("w", at(&r, 200)).modal.unwrap();
    assert_eq!((v.page, v.pages, v.rows.len()), (0, 5, PICK_ROWS));
    assert!(v.rows.iter().all(|x| x.sub != "p00"));
    for _ in 0..10 {
        r.flow.turn_page(true).unwrap();
    }
    let v = r.flow.snapshot("w", at(&r, 200)).modal.unwrap();
    assert_eq!((v.page, v.pages), (4, 5), "clamped at the last page");
    assert_eq!(v.rows.len(), 30 - 4 * PICK_ROWS);
    assert!(
        v.rows.iter().any(|x| x.sub == "p00" && !x.present),
        "the one who left is reachable"
    );
    for _ in 0..10 {
        r.flow.turn_page(false).unwrap();
    }
    assert_eq!(r.flow.snapshot("w", at(&r, 200)).modal.unwrap().page, 0);
}

#[test]
fn paging_only_works_in_the_picker() {
    let r = rig();
    assert_eq!(r.flow.turn_page(true), Err(Refused::NoSession));
    r.flow.open(Some(bob()), at(&r, 0));
    assert_eq!(r.flow.turn_page(true), Err(Refused::WrongStep));
}

#[test]
fn rows_list_present_people_first_then_the_most_recent() {
    let r = rig();
    r.flow.note_presence(ROOM, ["old"].into_iter(), at(&r, 0));
    r.flow.note_presence(ROOM, ["mid"].into_iter(), at(&r, 100));
    // `old` and `mid` left; `new` arrives.
    r.flow.note_presence(ROOM, ["new"].into_iter(), at(&r, 200));
    let rows = r.flow.recent_rows();
    let order: Vec<_> = rows.iter().map(|x| (x.sub.as_str(), x.present)).collect();
    assert_eq!(order, vec![("new", true), ("mid", false), ("old", false)]);
}

#[test]
fn sign_out_forgets_participants_draft_and_dialog() {
    let r = rig();
    feed(&r, "bob", Origin::Received, 10);
    let now = at(&r, 500);
    r.flow.note_presence(ROOM, ["bob"].into_iter(), now);
    r.flow.open(Some(bob()), now);
    r.flow.keep_draft(now).unwrap();
    r.flow.open(Some(bob()), now);
    r.flow.reset();
    let s = r.flow.snapshot("w", now);
    assert_eq!(s, ReportSnapshot::default());
    assert!(!r.ring.lock().unwrap().has_draft(now));
}

#[test]
fn end_to_end_send_against_a_fake_world_server_accepts_and_finishes() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            reader.read_line(&mut h).unwrap();
            let h = h.trim_end().to_ascii_lowercase();
            if h.is_empty() {
                break;
            }
            if let Some(v) = h.strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).unwrap();
        let reply = r#"{"report":{"report_id":"r-9","has_clip":true,"integrity":"verified"}}"#;
        let resp = format!(
            "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
            reply.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
        (line, body.len())
    });

    let r = rig();
    feed(&r, "bob", Origin::Received, 25);
    let now = at(&r, 600);
    to_confirm(&r, now);
    let job = r.flow.begin_send(url, "tok".into()).unwrap();
    job.run(&r.flow);
    let (line, body_len) = server.join().unwrap();
    assert!(line.contains("target_sub=bob") && line.contains("reason=harassment"));
    assert!(body_len > 0, "the clip travelled");
    assert!(matches!(
        step(&r, now),
        StepView::Done {
            has_clip: true,
            integrity: Some(_)
        }
    ));
}
