use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header, Validation};
use pkcs1::EncodeRsaPrivateKey;
use pkcs8::EncodePublicKey;
use rsa::traits::PublicKeyParts;
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

#[derive(Debug, Serialize, Deserialize)]
struct TinyClaims {
    sub: String,
    exp: i64,
}

struct CountingMetrics {
    hard_stale: AtomicU64,
}

impl JwksMetrics for CountingMetrics {
    fn set_jwks_fetched_at(&self, _at: Instant) {}
    fn inc_jwks_hard_stale(&self) {
        self.hard_stale.fetch_add(1, Ordering::Relaxed);
    }
}

struct RsaFixture {
    encoding: EncodingKey,
    decoding: DecodingKey,
    jwks_json: String,
}

fn generate_rsa_fixture(kid: &str) -> std::result::Result<RsaFixture, Box<dyn std::error::Error>> {
    let mut rng = rand::thread_rng();
    let private = RsaPrivateKey::new(&mut rng, 2048)?;
    let priv_pem = private.to_pkcs1_pem(pkcs1::LineEnding::LF)?;
    let pub_key = private.to_public_key();
    let pub_pem = pub_key.to_public_key_pem(pkcs8::LineEnding::LF)?;
    let encoding = EncodingKey::from_rsa_pem(priv_pem.as_bytes())?;
    let decoding = DecodingKey::from_rsa_pem(pub_pem.as_bytes())?;
    let n = URL_SAFE_NO_PAD.encode(pub_key.n().to_bytes_be());
    let e = URL_SAFE_NO_PAD.encode(pub_key.e().to_bytes_be());
    let jwks_json = serde_json::json!({
        "keys": [{ "kid": kid, "kty": "RSA", "n": n, "e": e }]
    })
    .to_string();
    Ok(RsaFixture {
        encoding,
        decoding,
        jwks_json,
    })
}

fn sign_tiny_jwt(
    kid: &str,
    encoding: &EncodingKey,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(kid.into());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    Ok(encode(
        &header,
        &TinyClaims {
            sub: "t".into(),
            exp: now + 600,
        },
        encoding,
    )?)
}

fn tiny_validation() -> Validation {
    let mut validation = Validation::new(Algorithm::RS256);
    validation.validate_aud = false;
    validation.set_required_spec_claims(&["exp", "sub"]);
    validation
}

fn write_http_response(
    stream: &mut std::net::TcpStream,
    status: &str,
    body: &str,
) -> std::io::Result<()> {
    let mut req_buf = [0u8; 1024];
    let _ = stream.read(&mut req_buf);
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn test_rsa_jwt(
) -> std::result::Result<(WorldJwks, String, EncodingKey), Box<dyn std::error::Error>> {
    let fixture = generate_rsa_fixture("soft-kid")?;
    let jwks = WorldJwks::new("http://127.0.0.1:9");
    jwks.insert_decoding_key_for_test("soft-kid", fixture.decoding);
    let token = sign_tiny_jwt("soft-kid", &fixture.encoding)?;
    Ok((jwks, token, fixture.encoding))
}

#[test]
fn jwks_soft_accepts_hard_rejects_until_fresh() -> TestResult {
    let (jwks, token, _) = test_rsa_jwt()?;
    let validation = tiny_validation();

    jwks.set_fetched_at_age_for_test(Duration::from_secs(61));
    jwks.decode_claims::<TinyClaims>(&token, &validation)?;

    jwks.set_fetched_at_age_for_test(Duration::from_secs(301));
    let Err(err) = jwks.decode_claims::<TinyClaims>(&token, &validation) else {
        panic!("hard-stale must reject");
    };
    assert!(err.to_string().contains("hard-stale"), "got: {err:#}");

    jwks.set_fetched_at_age_for_test(Duration::from_secs(0));
    jwks.decode_claims::<TinyClaims>(&token, &validation)?;
    Ok(())
}

#[test]
fn has_usable_keys_false_when_empty_or_hard_stale() -> TestResult {
    let jwks = WorldJwks::new("http://127.0.0.1:9");
    assert!(!jwks.has_usable_keys());

    let (jwks, _, _) = test_rsa_jwt()?;
    assert!(jwks.has_usable_keys());
    jwks.set_fetched_at_age_for_test(Duration::from_secs(61));
    assert!(jwks.has_usable_keys(), "soft-stale still usable (SWR)");
    jwks.set_fetched_at_age_for_test(Duration::from_secs(301));
    assert!(!jwks.has_usable_keys(), "hard-stale must skip Manifest GET");
    Ok(())
}

#[test]
fn hard_stale_increments_metrics_hook() -> TestResult {
    let (jwks, token, _) = test_rsa_jwt()?;
    let metrics = Arc::new(CountingMetrics {
        hard_stale: AtomicU64::new(0),
    });
    jwks.set_metrics(Arc::clone(&metrics) as Arc<dyn JwksMetrics>);
    let validation = tiny_validation();

    jwks.set_fetched_at_age_for_test(Duration::from_secs(301));
    assert!(jwks
        .decode_claims::<TinyClaims>(&token, &validation)
        .is_err());
    assert_eq!(metrics.hard_stale.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn unknown_kid_rejects_without_http_and_cools_down() -> TestResult {
    let (jwks, _, encoding) = test_rsa_jwt()?;
    let token = sign_tiny_jwt("missing-kid", &encoding)?;
    let validation = tiny_validation();

    let Err(err) = jwks.decode_claims::<TinyClaims>(&token, &validation) else {
        panic!("unknown kid must reject");
    };
    assert!(err.to_string().contains("unknown kid"), "got: {err:#}");
    let Some(first_kick) = jwks.last_unknown_kid_kick_for_test() else {
        panic!("kick must be recorded");
    };

    let Err(err2) = jwks.decode_claims::<TinyClaims>(&token, &validation) else {
        panic!("still unknown kid must reject");
    };
    assert!(err2.to_string().contains("unknown kid"));
    let Some(second_kick) = jwks.last_unknown_kid_kick_for_test() else {
        panic!("kick must still be set");
    };
    assert_eq!(
        first_kick, second_kick,
        "cooldown must not re-stamp kick within 1s"
    );
    Ok(())
}

#[test]
fn empty_cache_rejects_without_http() {
    let jwks = WorldJwks::new("http://127.0.0.1:9");
    let mut validation = Validation::new(Algorithm::RS256);
    validation.validate_aud = false;
    let Err(err) =
        jwks.decode_claims::<TinyClaims>("eyJhbGciOiJSUzI1NiIsImtpZCI6InQifQ.e30.e30", &validation)
    else {
        panic!("empty cache must reject");
    };
    assert!(
        err.to_string().contains("JWKS cache empty") || err.to_string().contains("JWT header"),
        "got: {err:#}"
    );
}

#[test]
fn retarget_same_url_is_noop_and_preserves_cache() -> TestResult {
    let fixture = generate_rsa_fixture("same-kid")?;
    let jwks = WorldJwks::new("http://127.0.0.1:4003");
    jwks.insert_decoding_key_for_test("same-kid", fixture.decoding);

    assert!(!jwks.retarget_world("http://127.0.0.1:4003"));
    assert!(!jwks.retarget_world("http://127.0.0.1:4003/"));
    assert!(jwks.has_usable_keys(), "same URL retarget must keep cache");

    assert!(jwks.retarget_world("http://127.0.0.1:4004"));
    assert!(
        !jwks.has_usable_keys(),
        "different URL retarget must clear cache fail-closed"
    );
    Ok(())
}

#[test]
fn a_to_b_to_a_stale_response_is_discarded_without_key_mixup() -> TestResult {
    let fix_a_old = generate_rsa_fixture("kid-a-old")?;
    let fix_a_new = generate_rsa_fixture("kid-a-new")?;
    let fix_b = generate_rsa_fixture("kid-b")?;

    let token_a_old = sign_tiny_jwt("kid-a-old", &fix_a_old.encoding)?;
    let token_a_new = sign_tiny_jwt("kid-a-new", &fix_a_new.encoding)?;
    let token_b = sign_tiny_jwt("kid-b", &fix_b.encoding)?;

    let listener_a = TcpListener::bind("127.0.0.1:0")?;
    let addr_a = listener_a.local_addr()?;
    let url_a = format!("http://{addr_a}");
    let url_b = "http://127.0.0.1:9".to_string();

    let (arrived_tx, arrived_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let body_old = fix_a_old.jwks_json.clone();
    let body_new = fix_a_new.jwks_json.clone();

    let server_a = thread::spawn(move || -> std::io::Result<()> {
        // Request 1 (gen=1): hold response until main thread finishes A -> B -> A switch.
        let (mut s1, _) = listener_a.accept()?;
        let _ = arrived_tx.send(());
        let _ = release_rx.recv();
        write_http_response(&mut s1, "200 OK", &body_old)?;

        // Request 2 (gen=3): respond immediately with the fresh A key.
        let (mut s2, _) = listener_a.accept()?;
        write_http_response(&mut s2, "200 OK", &body_new)?;
        Ok(())
    });

    let jwks = Arc::new(WorldJwks::new(&url_a));
    let jwks_t1 = Arc::clone(&jwks);
    let t1 = thread::spawn(move || jwks_t1.refresh_once());

    arrived_rx.recv_timeout(Duration::from_secs(2))?;
    // Switch A -> B -> A while A(gen=1) is still in flight.
    assert!(jwks.retarget_world(&url_b));
    assert!(jwks.retarget_world(&url_a));
    // Release stale A(gen=1) response.
    release_tx.send(())?;

    let outcome_t1 = t1.join().map_err(|_| "t1 panicked")??;
    assert_eq!(outcome_t1, RefreshOutcome::DiscardedStale);

    // Cache must remain empty (fail-closed) after stale response is discarded.
    let validation = tiny_validation();
    assert!(!jwks.has_usable_keys());
    assert!(jwks
        .decode_claims::<TinyClaims>(&token_a_old, &validation)
        .is_err());

    // Fresh fetch for A(gen=3) succeeds and accepts only the new A key.
    assert_eq!(jwks.refresh_once()?, RefreshOutcome::Updated);
    assert!(jwks.has_usable_keys());
    jwks.decode_claims::<TinyClaims>(&token_a_new, &validation)?;
    assert!(jwks
        .decode_claims::<TinyClaims>(&token_a_old, &validation)
        .is_err());
    assert!(jwks
        .decode_claims::<TinyClaims>(&token_b, &validation)
        .is_err());

    server_a.join().map_err(|_| "server_a panicked")??;
    Ok(())
}

#[test]
fn a_to_b_stale_response_does_not_overwrite_b_keys() -> TestResult {
    let fix_a = generate_rsa_fixture("kid-a")?;
    let fix_b = generate_rsa_fixture("kid-b")?;
    let token_a = sign_tiny_jwt("kid-a", &fix_a.encoding)?;
    let token_b = sign_tiny_jwt("kid-b", &fix_b.encoding)?;

    let listener_a = TcpListener::bind("127.0.0.1:0")?;
    let url_a = format!("http://{}", listener_a.local_addr()?);
    let listener_b = TcpListener::bind("127.0.0.1:0")?;
    let url_b = format!("http://{}", listener_b.local_addr()?);

    let (arrived_tx, arrived_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let body_a = fix_a.jwks_json.clone();
    let body_b = fix_b.jwks_json.clone();

    let server_a = thread::spawn(move || -> std::io::Result<()> {
        let (mut s, _) = listener_a.accept()?;
        let _ = arrived_tx.send(());
        let _ = release_rx.recv();
        write_http_response(&mut s, "200 OK", &body_a)
    });
    let server_b = thread::spawn(move || -> std::io::Result<()> {
        let (mut s, _) = listener_b.accept()?;
        write_http_response(&mut s, "200 OK", &body_b)
    });

    let jwks = Arc::new(WorldJwks::new(&url_a));
    let jwks_t1 = Arc::clone(&jwks);
    let t1 = thread::spawn(move || jwks_t1.refresh_once());

    arrived_rx.recv_timeout(Duration::from_secs(2))?;
    assert!(jwks.retarget_world(&url_b));
    // Fetch B(gen=2) while A(gen=1) is still blocked.
    assert_eq!(jwks.refresh_once()?, RefreshOutcome::Updated);

    // Release delayed A(gen=1) response — must be discarded without clobbering B.
    release_tx.send(())?;
    assert_eq!(
        t1.join().map_err(|_| "t1 panicked")??,
        RefreshOutcome::DiscardedStale
    );

    let validation = tiny_validation();
    jwks.decode_claims::<TinyClaims>(&token_b, &validation)?;
    assert!(jwks
        .decode_claims::<TinyClaims>(&token_a, &validation)
        .is_err());

    server_a.join().map_err(|_| "server_a panicked")??;
    server_b.join().map_err(|_| "server_b panicked")??;
    Ok(())
}

struct GatedServer {
    url: String,
    arrived_rx: mpsc::Receiver<()>,
    release_tx: mpsc::Sender<()>,
    requests: Arc<AtomicUsize>,
    handle: thread::JoinHandle<std::io::Result<()>>,
}

fn spawn_gated_jwks_server(body: String) -> std::io::Result<GatedServer> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let (arrived_tx, arrived_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let requests = Arc::new(AtomicUsize::new(0));
    let req_srv = Arc::clone(&requests);
    let handle = thread::spawn(move || -> std::io::Result<()> {
        let (mut s, _) = listener.accept()?;
        req_srv.fetch_add(1, Ordering::SeqCst);
        let _ = arrived_tx.send(());
        let _ = release_rx.recv();
        write_http_response(&mut s, "200 OK", &body)
    });
    Ok(GatedServer {
        url,
        arrived_rx,
        release_tx,
        requests,
        handle,
    })
}

#[test]
fn concurrent_refresh_for_same_generation_is_deduplicated() -> TestResult {
    let fix = generate_rsa_fixture("kid-dedup")?;
    let srv = spawn_gated_jwks_server(fix.jwks_json)?;
    let jwks = Arc::new(WorldJwks::new(&srv.url));
    let t1 = {
        let j = Arc::clone(&jwks);
        thread::spawn(move || j.refresh_once())
    };
    srv.arrived_rx.recv_timeout(Duration::from_secs(2))?;
    assert!(matches!(
        jwks.refresh_once()?,
        RefreshOutcome::SkippedInFlight { .. }
    ));
    srv.release_tx.send(())?;
    assert_eq!(
        t1.join().map_err(|_| "t1 panicked")??,
        RefreshOutcome::Updated
    );
    assert_eq!(srv.requests.load(Ordering::SeqCst), 1);
    srv.handle.join().map_err(|_| "server panicked")??;
    Ok(())
}

#[test]
fn background_refresh_fails_closed_while_unavailable_and_recovers() -> TestResult {
    let fix = generate_rsa_fixture("kid-recover")?;
    let token = sign_tiny_jwt("kid-recover", &fix.encoding)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);

    let healthy = Arc::new(AtomicBool::new(false));
    let healthy_srv = Arc::clone(&healthy);
    let (first_done_tx, first_done_rx) = mpsc::channel::<()>();
    let body = fix.jwks_json.clone();

    let server = thread::spawn(move || -> std::io::Result<()> {
        // Request 1: fail with 503 while unhealthy.
        let (mut s1, _) = listener.accept()?;
        let status1 = if healthy_srv.load(Ordering::SeqCst) {
            "200 OK"
        } else {
            "503 Service Unavailable"
        };
        let b1 = if healthy_srv.load(Ordering::SeqCst) {
            body.as_str()
        } else {
            "{}"
        };
        write_http_response(&mut s1, status1, b1)?;
        let _ = first_done_tx.send(());

        // Request 2: serve valid JWKS after recovery.
        let (mut s2, _) = listener.accept()?;
        write_http_response(&mut s2, "200 OK", &body)?;
        Ok(())
    });

    let jwks = Arc::new(WorldJwks::new(&url));
    let validation = tiny_validation();
    // spawn_background_refresh must return immediately without blocking on HTTP.
    let started = Instant::now();
    jwks.spawn_background_refresh();
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "spawn_background_refresh must be non-blocking"
    );

    // Wait for initial failed attempt to finish clearing in-flight state (no fixed sleep).
    first_done_rx.recv_timeout(Duration::from_secs(2))?;
    let idle_deadline = Instant::now() + Duration::from_secs(2);
    while jwks.is_refresh_in_flight_for_test() && Instant::now() < idle_deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !jwks.is_refresh_in_flight_for_test(),
        "initial failed fetch must clear in-flight guard"
    );
    assert!(!jwks.has_usable_keys());
    assert!(jwks
        .decode_claims::<TinyClaims>(&token, &validation)
        .is_err());

    // Recover server and trigger async refresh.
    healthy.store(true, Ordering::SeqCst);
    jwks.request_refresh();

    let deadline = Instant::now() + Duration::from_secs(2);
    while !jwks.has_usable_keys() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(jwks.has_usable_keys(), "cache must recover after refresh");
    jwks.decode_claims::<TinyClaims>(&token, &validation)?;

    server.join().map_err(|_| "server panicked")??;
    Ok(())
}

#[test]
fn refresh_waits_for_in_flight_same_generation_without_duplicate_http() -> TestResult {
    let fix = generate_rsa_fixture("kid-wait")?;
    let srv = spawn_gated_jwks_server(fix.jwks_json)?;
    let jwks = Arc::new(WorldJwks::new(&srv.url));
    let t1 = {
        let j = Arc::clone(&jwks);
        thread::spawn(move || j.refresh())
    };
    srv.arrived_rx.recv_timeout(Duration::from_secs(2))?;

    let (t2_done_tx, t2_done_rx) = mpsc::channel::<bool>();
    let t2 = {
        let j = Arc::clone(&jwks);
        thread::spawn(move || {
            let res = j.refresh();
            let _ = t2_done_tx.send(j.has_usable_keys());
            res
        })
    };
    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while jwks.in_flight_waiters.load(Ordering::SeqCst) == 0 && Instant::now() < wait_deadline {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(jwks.in_flight_waiters.load(Ordering::SeqCst) >= 1);
    assert!(t2_done_rx.try_recv().is_err(), "t2 must wait for t1");

    srv.release_tx.send(())?;
    assert!(t2_done_rx.recv_timeout(Duration::from_secs(2))?);
    t1.join().map_err(|_| "t1 panicked")??;
    t2.join().map_err(|_| "t2 panicked")??;
    assert_eq!(srv.requests.load(Ordering::SeqCst), 1);
    srv.handle.join().map_err(|_| "server panicked")??;
    Ok(())
}
