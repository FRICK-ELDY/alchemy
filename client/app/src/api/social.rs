//! auth-server Social HTTP helpers (x0152).
//!
//! Guarantees: [`friends_among`] asks only about the ids it is given (≤ [`MAX_QUERY`] per request,
//! larger inputs are split), sends the Bearer token only to the configured auth URL, and either
//! returns the **complete** answer or an error — a failed batch never yields a partial friend
//! list. The reply is reduced to ids that were actually asked about. Request and response bodies
//! are not logged.
//! Non-guarantees: that the relation is current, retries, token refresh (the caller passes the
//! current access token), and any server-side rate limiting.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use crate::friend_cache::MAX_QUERY;

/// Per-request timeout. The caller is a background thread; a hung auth server must not pin it.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct FriendsCheckResponse {
    friend_ids: Vec<String>,
}

/// Which of `user_ids` are accepted friends of the bearer. Splits into batches of
/// [`MAX_QUERY`]; any failing batch fails the whole call.
pub fn friends_among(
    auth_url: &str,
    access_token: &str,
    user_ids: &[String],
) -> Result<Vec<String>> {
    let base = auth_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/social/friends/check");
    let authz = format!("Bearer {access_token}");
    let mut friends = Vec::new();
    for batch in user_ids.chunks(MAX_QUERY) {
        let resp = match ureq::post(&url)
            .set("authorization", &authz)
            .timeout(HTTP_TIMEOUT)
            .send_json(serde_json::json!({ "user_ids": batch }))
        {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, _)) => bail!("friends check failed status={code}"),
            Err(err) => return Err(err).context("friends check request failed"),
        };
        let body: FriendsCheckResponse = resp.into_json().context("parse friends check")?;
        friends.extend(reduce_to_asked(batch, body.friend_ids));
    }
    Ok(friends)
}

/// Keep only ids that were asked about (a server cannot add peers), without duplicates.
fn reduce_to_asked(asked: &[String], answered: Vec<String>) -> Vec<String> {
    let asked: HashSet<&str> = asked.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    answered
        .into_iter()
        .filter(|id| asked.contains(id.as_str()) && seen.insert(id.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    fn ids(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("u{i}")).collect()
    }

    /// Serves `replies` (status line + JSON body) to consecutive requests and reports each
    /// request's `(request line, authorization header, body)`.
    fn fake_auth(
        replies: Vec<(u16, String)>,
    ) -> (String, mpsc::Receiver<(String, String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for (status, body) in replies {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request_line = String::new();
                reader.read_line(&mut request_line).expect("request line");
                let (mut authz, mut len) = (String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    let line = line.trim_end().to_owned();
                    if line.is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("authorization:") {
                        authz = v.trim().to_owned();
                    } else if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().expect("len");
                    }
                }
                let mut payload = vec![0u8; len];
                reader.read_exact(&mut payload).expect("body");
                let _ = tx.send((
                    request_line.trim_end().to_owned(),
                    authz,
                    String::from_utf8(payload).expect("utf8"),
                ));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (format!("http://{addr}/"), rx)
    }

    #[test]
    fn asks_only_about_the_given_ids_with_the_bearer_token() {
        let (url, rx) = fake_auth(vec![(200, r#"{"friend_ids":["u1"]}"#.into())]);
        let got = friends_among(&url, "tok-1", &ids(3)).expect("ok");
        assert_eq!(got, vec!["u1".to_owned()]);
        let (line, authz, body) = rx.recv().expect("request");
        assert_eq!(line, "POST /api/v1/social/friends/check HTTP/1.1");
        assert_eq!(authz, "bearer tok-1");
        assert_eq!(body, r#"{"user_ids":["u0","u1","u2"]}"#);
    }

    #[test]
    fn large_inputs_are_split_into_bounded_batches() {
        let (url, rx) = fake_auth(vec![
            (200, r#"{"friend_ids":["u0"]}"#.into()),
            (200, r#"{"friend_ids":["u64"]}"#.into()),
        ]);
        let got = friends_among(&url, "t", &ids(MAX_QUERY + 1)).expect("ok");
        assert_eq!(got, vec!["u0".to_owned(), "u64".to_owned()]);
        let first: serde_json::Value = serde_json::from_str(&rx.recv().unwrap().2).unwrap();
        let second: serde_json::Value = serde_json::from_str(&rx.recv().unwrap().2).unwrap();
        assert_eq!(first["user_ids"].as_array().unwrap().len(), MAX_QUERY);
        assert_eq!(second["user_ids"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn one_failing_batch_fails_the_whole_call() {
        let (url, _rx) = fake_auth(vec![
            (200, r#"{"friend_ids":["u0"]}"#.into()),
            (500, r#"{"error":"boom"}"#.into()),
        ]);
        let err = friends_among(&url, "t", &ids(MAX_QUERY + 1)).expect_err("partial answer");
        assert!(format!("{err:#}").contains("status=500"));
    }

    #[test]
    fn unauthorized_and_garbage_are_errors_not_empty_answers() {
        let (url, _rx) = fake_auth(vec![(401, r#"{"error":"nope"}"#.into())]);
        assert!(friends_among(&url, "t", &ids(1)).is_err());
        let (url, _rx) = fake_auth(vec![(200, "not json".into())]);
        assert!(friends_among(&url, "t", &ids(1)).is_err());
    }

    #[test]
    fn unreachable_server_is_an_error() {
        assert!(friends_among("http://127.0.0.1:9/", "t", &ids(1)).is_err());
    }

    #[test]
    fn answer_is_reduced_to_asked_ids_without_duplicates() {
        let asked = vec!["a".to_owned(), "b".to_owned()];
        let answered = vec![
            "b".to_owned(),
            "mallory".to_owned(),
            "b".to_owned(),
            "a".to_owned(),
        ];
        assert_eq!(
            reduce_to_asked(&asked, answered),
            vec!["b".to_owned(), "a".to_owned()]
        );
    }
}
