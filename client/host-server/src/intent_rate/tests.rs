use super::*;

fn pub_n(n: u8) -> Vec<u8> {
    vec![n; 32]
}

fn pub_i(i: usize, tag: u8) -> Vec<u8> {
    let mut bytes = [0u8; 32];
    bytes[0] = (i & 0xff) as u8;
    bytes[1] = ((i >> 8) & 0xff) as u8;
    bytes[2] = tag;
    bytes.to_vec()
}

#[test]
fn leave_always_allowed_without_consuming() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    for _ in 0..(STEADY_CAPACITY as u32) {
        assert!(lim.allow_steady(false, "u1", t0));
    }
    assert!(!lim.allow_steady(false, "u1", t0));
    assert!(lim.allow_steady(true, "u1", t0));
}

#[test]
fn steady_burst_then_refill() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    for _ in 0..(STEADY_CAPACITY as u32) {
        assert!(lim.allow_steady(false, "u2", t0));
    }
    assert!(!lim.allow_steady(false, "u2", t0));
    let t1 = t0 + Duration::from_secs(1);
    let mut ok = 0u32;
    for _ in 0..40 {
        if lim.allow_steady(false, "u2", t1) {
            ok += 1;
        }
    }
    assert!(
        (28..=32).contains(&ok),
        "expected ~30 after 1s refill, got {ok}"
    );
}

#[test]
fn bind_global_limits_unique_pubs() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let mut ok = 0u32;
    for i in 0..40u8 {
        if lim.allow_bind(&pub_n(i), t0) {
            ok += 1;
        }
    }
    assert_eq!(ok, BIND_GLOBAL_CAPACITY as u32);
}

#[test]
fn successful_bind_refund_frees_global_for_other_pub() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    for i in 0..(BIND_GLOBAL_CAPACITY as u8) {
        assert!(lim.allow_bind(&pub_n(i), t0));
        lim.refund_bind_global(t0);
    }
    // Net-zero global after refunds: a fresh pub still gets through.
    assert!(
        lim.allow_bind(&pub_n(200), t0),
        "refunded successful binds must not permanently drain global"
    );
}

#[test]
fn jwt_fail_keeps_global_spent() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let before = lim.bind_global_tokens(t0);
    assert!(lim.allow_bind(&pub_n(1), t0));
    lim.forget_session_pub(&pub_n(1));
    assert!(
        (lim.bind_global_tokens(t0) - (before - 1.0)).abs() < f64::EPSILON,
        "JWT-fail forget drops per-pub but global stay consumed"
    );
}

#[test]
fn bind_per_pub_exhaust_does_not_drain_global() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let pub_bytes = pub_n(7);
    for _ in 0..(BIND_CAPACITY as u32) {
        assert!(lim.allow_bind(&pub_bytes, t0));
        lim.refund_bind_global(t0); // simulate success so global stays full
    }
    let global_before = lim.bind_global_tokens(t0);
    assert!(!lim.allow_bind(&pub_bytes, t0));
    assert!(
        (lim.bind_global_tokens(t0) - global_before).abs() < f64::EPSILON,
        "per-pub deny must not consume global"
    );
}

#[test]
fn fresh_pub_with_exhausted_global_does_not_grow_pub_map() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    for i in 0..(BIND_GLOBAL_CAPACITY as u8) {
        assert!(lim.allow_bind(&pub_n(i), t0));
        // no refund → global empty
    }
    let pub_len = lim.by_session_pub.len();
    assert_eq!(pub_len, BIND_GLOBAL_CAPACITY as usize);
    let fresh = pub_n(200);
    assert!(!lim.allow_bind(&fresh, t0));
    assert!(
        !lim.by_session_pub.contains_key(&fresh),
        "global deny must not insert a fresh pub row"
    );
    assert_eq!(lim.by_session_pub.len(), pub_len);
}

#[test]
fn pub_deny_on_fresh_does_not_grow_maps_when_global_ok() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let pub_bytes = pub_n(7);
    for _ in 0..(BIND_CAPACITY as u32) {
        assert!(lim.allow_bind(&pub_bytes, t0));
        lim.refund_bind_global(t0);
    }
    let pub_len = lim.by_session_pub.len();
    let global_before = lim.bind_global_tokens(t0);
    assert!(!lim.allow_bind(&pub_bytes, t0));
    assert_eq!(lim.by_session_pub.len(), pub_len);
    assert!(
        (lim.bind_global_tokens(t0) - global_before).abs() < f64::EPSILON,
        "pub deny must not consume global"
    );
}

#[test]
fn successful_rebind_keeps_same_pub_bucket_when_not_forgotten() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let pub_bytes = pub_n(3);
    assert!(lim.allow_bind(&pub_bytes, t0));
    lim.refund_bind_global(t0);
    let after_one = lim.bind_pub_tokens(&pub_bytes, t0);
    lim.forget_session_pubs(&[pub_n(99)]);
    assert!(lim.by_session_pub.contains_key(&pub_bytes));
    assert!((lim.bind_pub_tokens(&pub_bytes, t0) - after_one).abs() < f64::EPSILON);
}

#[test]
fn bind_pub_map_capped_without_idle_gc() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    for i in 0..MAX_BIND_PUBS {
        let key = pub_i(i, 1);
        assert!(lim.allow_bind(&key, t0), "fill slot {i}");
        lim.refund_bind_global(t0); // keep global from blocking the fill
    }
    assert_eq!(lim.by_session_pub.len(), MAX_BIND_PUBS);
    let overflow = pub_n(42);
    assert!(!lim.allow_bind(&overflow, t0));
    assert!(!lim.by_session_pub.contains_key(&overflow));
    assert_eq!(lim.by_session_pub.len(), MAX_BIND_PUBS);
}

#[test]
fn idle_bind_pubs_gc_before_insert_at_cap() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    for i in 0..MAX_BIND_PUBS {
        let key = pub_i(i, 2);
        assert!(lim.allow_bind(&key, t0));
        lim.refund_bind_global(t0);
    }
    assert_eq!(lim.by_session_pub.len(), MAX_BIND_PUBS);
    let t1 = t0 + BIND_PUB_IDLE + Duration::from_millis(1);
    let fresh = pub_n(99);
    assert!(
        lim.allow_bind(&fresh, t1),
        "idle GC must free a slot for a new pub"
    );
    assert!(lim.by_session_pub.contains_key(&fresh));
    assert!(lim.by_session_pub.len() <= MAX_BIND_PUBS);
}

#[test]
fn deny_path_does_not_refresh_bind_pub_idle() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    // Fill map with unique pubs; exhaust per-pub while refunding global.
    let mut keys = Vec::with_capacity(MAX_BIND_PUBS);
    for i in 0..MAX_BIND_PUBS {
        let key = pub_i(i, 3);
        for _ in 0..(BIND_CAPACITY as u32) {
            assert!(lim.allow_bind(&key, t0));
            lim.refund_bind_global(t0);
        }
        assert_eq!(lim.bind_pub_last_consume(&key), Some(t0));
        keys.push(key);
    }
    assert_eq!(lim.by_session_pub.len(), MAX_BIND_PUBS);

    // Short dt: pub still empty (< 1 refilled token) but global.has_token refills.
    let t_mid = t0 + Duration::from_millis(10);
    for key in &keys {
        assert!(!lim.allow_bind(key, t_mid));
        assert_eq!(
            lim.bind_pub_last_consume(key),
            Some(t0),
            "pub deny must not move last_consume"
        );
        let refill_last = lim.bind_pub_refill_last(key).expect("pub row");
        assert!(
            refill_last > t0,
            "deny still refills the token clock (separate from idle)"
        );
    }

    let t_idle = t0 + BIND_PUB_IDLE + Duration::from_millis(1);
    let fresh = pub_n(77);
    assert!(
        lim.allow_bind(&fresh, t_idle),
        "deny-only traffic must not prevent idle GC after BIND_PUB_IDLE from last consume"
    );
    assert!(lim.by_session_pub.contains_key(&fresh));
}

#[test]
fn refund_bind_global_noop_when_never_consumed() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    lim.refund_bind_global(t0);
    assert!(
        lim.bind_global.is_none(),
        "mis-ordered refund must not mint a full global bucket"
    );
    assert!((lim.bind_global_tokens(t0) - BIND_GLOBAL_CAPACITY).abs() < f64::EPSILON);
}

#[test]
fn allow_bind_takes_only_session_pub_no_zenoh_source() {
    // P2-14: bind budget is keyed solely by session_pub; there is no Sample-ID
    // parameter that a publisher could rotate to reset the bucket.
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let pub_bytes = pub_n(9);
    for _ in 0..(BIND_CAPACITY as u32) {
        assert!(lim.allow_bind(&pub_bytes, t0));
        lim.refund_bind_global(t0);
    }
    assert!(
        !lim.allow_bind(&pub_bytes, t0),
        "same session_pub must share one per-pub budget across attempts"
    );
}

#[test]
fn should_forget_after_bind_fail_only_when_unbound() {
    assert!(IntentRateLimiter::should_forget_after_bind_fail(false));
    assert!(!IntentRateLimiter::should_forget_after_bind_fail(true));
}

#[test]
fn after_bind_jwt_fail_forgets_unbound_keeps_bound() {
    let mut lim = IntentRateLimiter::new();
    let t0 = Instant::now();
    let unbound = pub_n(11);
    let bound = pub_n(12);
    assert!(lim.allow_bind(&unbound, t0));
    assert!(lim.allow_bind(&bound, t0));
    let bound_tokens = lim.bind_pub_tokens(&bound, t0);

    lim.after_bind_jwt_fail(&bound, true);
    assert!(
        lim.by_session_pub.contains_key(&bound),
        "already-bound JWT fail must keep per-pub row"
    );
    assert!((lim.bind_pub_tokens(&bound, t0) - bound_tokens).abs() < f64::EPSILON);

    lim.after_bind_jwt_fail(&unbound, false);
    assert!(
        !lim.by_session_pub.contains_key(&unbound),
        "unbound JWT fail must forget per-pub row"
    );
    // Global spend from both allow_bind calls remains (no refund on fail path).
    assert!((lim.bind_global_tokens(t0) - (BIND_GLOBAL_CAPACITY - 2.0)).abs() < f64::EPSILON);
}
