use super::*;

#[test]
fn load_unauth_home_mesh_loads_coin_or_placeholder() {
    // Fixture present in client/fixtures during unit tests.
    let out = load_unauth_home_mesh();
    assert!(matches!(
        out,
        AuthMeshLoad::Ready(_) | AuthMeshLoad::Placeholder { .. }
    ));
}

#[test]
fn asset_uri_authority_gate_allows_relative_and_connected_host_only() {
    assert!(asset_uri_authority_allowed(
        None,
        "https://assets.example.com"
    ));
    assert!(asset_uri_authority_allowed(None, "http://127.0.0.1:4002/"));
    assert!(asset_uri_authority_allowed(
        Some("assets.example.com"),
        "https://assets.example.com:8443/prefix"
    ));
    assert!(asset_uri_authority_allowed(
        Some("ASSETS.EXAMPLE.COM"),
        "https://assets.example.com"
    ));
    // Unknown external domain must be rejected (no Bearer leak / IP grabber).
    assert!(!asset_uri_authority_allowed(
        Some("evil.example.org"),
        "https://assets.example.com"
    ));
    assert!(!asset_uri_authority_allowed(
        Some("assets.example.com"),
        "http://127.0.0.1:4002"
    ));
    // Malformed / userinfo / bad port / trailing-garbage IPv6 assets_url fails closed.
    assert!(!asset_uri_authority_allowed(
        Some("assets.example.com"),
        "https://user@assets.example.com"
    ));
    assert!(!asset_uri_authority_allowed(
        Some("assets.example.com"),
        "ftp://assets.example.com"
    ));
    assert!(!asset_uri_authority_allowed(
        Some("assets.example.com"),
        "https://assets.example.com:notaport"
    ));
    assert!(asset_uri_authority_allowed(
        Some("assets.example.com"),
        "HTTPS://assets.example.com:443/"
    ));
    assert_eq!(extract_http_url_host("http://[::1]foo"), None);
    assert_eq!(extract_http_url_host("http://[::1]:4002"), Some("::1"));
}

#[test]
fn load_auth_mesh_for_asset_uri_rejects_external_authority_without_http() {
    let uri = "alch://evil.example.org/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
    let out = load_auth_mesh_for_asset_uri(
        "https://assets.example.com",
        uri,
        "secret-bearer-token",
        None,
    );
    match out {
        AuthMeshLoad::Placeholder { status, .. } => {
            assert!(
                status.contains("not permitted"),
                "unexpected status: {status}"
            );
        }
        AuthMeshLoad::Ready(_) => panic!("external authority must fail closed"),
    }
}
