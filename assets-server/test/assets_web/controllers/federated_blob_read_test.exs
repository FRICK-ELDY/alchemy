defmodule AssetsWeb.FederatedBlobReadTest do
  use AssetsWeb.ConnCase, async: false, cas: true

  alias Assets.PlaceHashCache
  alias Assets.TestAuthHelpers
  alias Assets.TestPlaceReadHelpers
  alias Assets.World.FederatedWorlds

  @owner_sub "22222222-2222-4222-8222-222222222222"
  @federated_iss "https://world.site-a.example"
  @untrusted_iss "https://world.evil.example"

  setup do
    %{signer: auth_signer} = TestAuthHelpers.install_test_auth!()
    prev_worlds = Application.get_env(:assets, :federated_worlds)
    prev_public = Application.get_env(:assets, :public_read_blake3s)

    FederatedWorlds.clear_test_worlds!()
    Application.put_env(:assets, :federated_worlds, [])
    Application.put_env(:assets, :public_read_blake3s, [])

    on_exit(fn ->
      FederatedWorlds.clear_test_worlds!()
      Application.put_env(:assets, :federated_worlds, prev_worlds || [])
      Application.put_env(:assets, :public_read_blake3s, prev_public || [])
    end)

    %{auth_signer: auth_signer}
  end

  defp generate_world_keypair do
    jwk = JOSE.JWK.generate_key({:rsa, 2048})
    public_jwk = JOSE.JWK.to_public(jwk)

    kid =
      case JOSE.JWK.thumbprint(public_jwk) do
        {:kid, k} -> k
        k when is_binary(k) -> k
      end

    {_fields, jwk_map} = JOSE.JWK.to_map(public_jwk)
    {_type, private_pem} = JOSE.JWK.to_pem(jwk)

    verify_signer =
      Joken.Signer.create("RS256", %{
        "kty" => "RSA",
        "n" => jwk_map["n"],
        "e" => jwk_map["e"],
        "kid" => kid
      })

    sign_signer = Joken.Signer.create("RS256", %{"pem" => private_pem}, %{"kid" => kid})
    %{kid: kid, sign_signer: sign_signer, verify_signer: verify_signer}
  end

  defp federated_place_read_token(signer, iss, opts) do
    room_id = Keyword.get(opts, :room_id, "fed-room-1")
    revision = Keyword.get(opts, :revision, 1)
    manifest_blake3 = Keyword.get(opts, :manifest_blake3, String.duplicate("cd", 32))
    sub = Keyword.get(opts, :sub, "remote-user-sub")
    extra = Keyword.get(opts, :extra_blake3, [])

    claims = %{
      "typ" => "place_read",
      "sub" => sub,
      "room_id" => room_id,
      "revision" => revision,
      "host_generation" => 1,
      "manifest_blake3" => manifest_blake3,
      "extra_blake3" => extra,
      "jti" => "fed-jti-#{System.unique_integer([:positive])}",
      "iss" => iss,
      "aud" => "alchemy-assets-place-read"
    }

    config =
      Joken.Config.default_claims(default_exp: 300, iss: iss, aud: "alchemy-assets-place-read")
      |> Joken.Config.add_claim("typ", fn -> "place_read" end, &(&1 == "place_read"))
      |> Joken.Config.add_claim("sub", fn -> nil end, &is_binary/1)
      |> Joken.Config.add_claim("room_id", fn -> nil end, &is_binary/1)
      |> Joken.Config.add_claim("revision", fn -> nil end, &is_integer/1)
      |> Joken.Config.add_claim("host_generation", fn -> nil end, &is_integer/1)
      |> Joken.Config.add_claim("manifest_blake3", fn -> nil end, &is_binary/1)
      |> Joken.Config.add_claim("extra_blake3", fn -> [] end, &is_list/1)
      |> Joken.Config.add_claim("jti", fn -> nil end, &is_binary/1)

    {:ok, token, _} = Joken.generate_and_sign(config, claims, signer)
    token
  end

  defp upload_blob(auth_signer, bytes) do
    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(auth_signer, @owner_sub)
      |> put_req_header("content-type", "application/octet-stream")
      |> post("/api/v1/blobs", bytes)

    %{"blake3" => blake3} = json_response(conn, 201)
    blake3
  end

  test "rejects unregistered external World PlaceRead with 401", %{auth_signer: auth_signer} do
    blake3 = upload_blob(auth_signer, "federated-secret-mesh")
    untrusted_keys = generate_world_keypair()
    token = federated_place_read_token(untrusted_keys.sign_signer, @untrusted_iss, [])

    conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", token)
      |> get("/api/v1/blobs/#{blake3}")

    assert %{"error" => "invalid_federated_place_read"} = json_response(conn, 401)
  end

  test "rejects local-issuer PlaceRead without local User Bearer with 401", %{
    auth_signer: auth_signer
  } do
    blake3 = upload_blob(auth_signer, "local-only-mesh")
    %{signer: local_world_signer} = TestPlaceReadHelpers.install_test_world_jwks!()
    manifest_hash = String.duplicate("ab", 32)
    TestPlaceReadHelpers.seed_scene_hashes("local", 1, manifest_hash, [blake3])

    local_pr =
      TestPlaceReadHelpers.place_read_token(local_world_signer,
        sub: @owner_sub,
        room_id: "local",
        revision: 1,
        manifest_blake3: manifest_hash
      )

    conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", local_pr)
      |> get("/api/v1/blobs/#{blake3}")

    assert %{"error" => "invalid_federated_place_read"} = json_response(conn, 401)
  end

  test "allows approved federated World PlaceRead only for hashes in its verified scene", %{
    auth_signer: auth_signer
  } do
    allowed_bytes = "federated-scene-mesh-bytes"
    allowed_blake3 = upload_blob(auth_signer, allowed_bytes)
    other_blake3 = upload_blob(auth_signer, "not-in-federated-scene")

    fed_keys = generate_world_keypair()
    manifest_hash = String.duplicate("ef", 32)

    FederatedWorlds.install_test_world!(
      %{
        issuer: @federated_iss,
        jwks_url: "https://world.site-a.example/.well-known/jwks.json",
        place_hashes_base_url: "https://world.site-a.example"
      },
      %{fed_keys.kid => fed_keys.verify_signer}
    )

    PlaceHashCache.put_federated(@federated_iss, "fed-room-1", 1, manifest_hash, [allowed_blake3])

    token =
      federated_place_read_token(fed_keys.sign_signer, @federated_iss,
        room_id: "fed-room-1",
        revision: 1,
        manifest_blake3: manifest_hash
      )

    # Covered blake3 -> 200 octet-stream + nosniff without any Authorization header
    ok_conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", token)
      |> get("/api/v1/blobs/#{allowed_blake3}")

    assert response(ok_conn, 200) == allowed_bytes
    assert get_resp_header(ok_conn, "content-type") == ["application/octet-stream"]
    assert get_resp_header(ok_conn, "x-content-type-options") == ["nosniff"]

    # Uncovered blake3 -> 403 forbidden
    denied_conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", token)
      |> get("/api/v1/blobs/#{other_blake3}")

    assert %{"error" => "forbidden"} = json_response(denied_conn, 403)
  end

  test "explicit PublicRead allowlist serves only opted-in blobs and invalid Bearer never falls back",
       %{auth_signer: auth_signer} do
    pub_bytes = "explicit-public-blob"
    pub_blake3 = upload_blob(auth_signer, pub_bytes)
    priv_blake3 = upload_blob(auth_signer, "private-blob")

    # Default empty -> 401 missing_auth_token
    assert %{"error" => "missing_auth_token"} =
             build_conn() |> get("/api/v1/blobs/#{pub_blake3}") |> json_response(401)

    Application.put_env(:assets, :public_read_blake3s, [pub_blake3])

    # Opted-in public blob -> 200 without Authorization (including when an in-room client
    # sends its home World's unregistered X-Alchemy-Place-Read header)
    ok_conn = build_conn() |> get("/api/v1/blobs/#{pub_blake3}")
    assert response(ok_conn, 200) == pub_bytes

    untrusted_keys = generate_world_keypair()
    untrusted_pr = federated_place_read_token(untrusted_keys.sign_signer, @untrusted_iss, [])

    ok_with_pr_conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", untrusted_pr)
      |> get("/api/v1/blobs/#{pub_blake3}")

    assert response(ok_with_pr_conn, 200) == pub_bytes

    # Non-public blob still -> 401
    assert %{"error" => "missing_auth_token"} =
             build_conn() |> get("/api/v1/blobs/#{priv_blake3}") |> json_response(401)

    # Invalid Authorization Bearer must fail closed (401) and never fall back to PublicRead
    bad_bearer_conn =
      build_conn()
      |> put_req_header("authorization", "Bearer invalid.jwt.token")
      |> get("/api/v1/blobs/#{pub_blake3}")

    assert %{"error" => "invalid_auth_token"} = json_response(bad_bearer_conn, 401)
  end

  test "removing a federated World from ledger revokes cached PlaceRead immediately and traversal room_id is rejected",
       %{auth_signer: auth_signer} do
    bytes = "revocation-check-blob"
    blake3 = upload_blob(auth_signer, bytes)
    fed_keys = generate_world_keypair()
    manifest_hash = String.duplicate("cd", 32)

    FederatedWorlds.install_test_world!(
      %{
        issuer: @federated_iss,
        jwks_url: "https://world.site-a.example/.well-known/jwks.json",
        place_hashes_base_url: "https://world.site-a.example"
      },
      %{fed_keys.kid => fed_keys.verify_signer}
    )

    PlaceHashCache.put_federated(@federated_iss, "fed-room-revoke", 1, manifest_hash, [blake3])

    token =
      federated_place_read_token(fed_keys.sign_signer, @federated_iss,
        room_id: "fed-room-revoke",
        manifest_blake3: manifest_hash
      )

    # 1) Succeeds while approved (populates verify cache)
    ok_conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", token)
      |> get("/api/v1/blobs/#{blake3}")

    assert response(ok_conn, 200) == bytes

    # 2) Removing from ledger revokes immediately even within verify-cache TTL
    FederatedWorlds.clear_test_worlds!()

    revoked_conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", token)
      |> get("/api/v1/blobs/#{blake3}")

    assert %{"error" => "invalid_federated_place_read"} = json_response(revoked_conn, 401)

    # 3) Path traversal room_id is rejected even from an approved federated World
    FederatedWorlds.install_test_world!(
      %{
        issuer: @federated_iss,
        jwks_url: "https://world.site-a.example/.well-known/jwks.json",
        place_hashes_base_url: "https://world.site-a.example"
      },
      %{fed_keys.kid => fed_keys.verify_signer}
    )

    traversal_token =
      federated_place_read_token(fed_keys.sign_signer, @federated_iss,
        room_id: "../../admin",
        manifest_blake3: manifest_hash
      )

    traversal_conn =
      build_conn()
      |> put_req_header("x-alchemy-place-read", traversal_token)
      |> get("/api/v1/blobs/#{blake3}")

    assert %{"error" => "invalid_federated_place_read"} = json_response(traversal_conn, 401)
  end

  test "rotating federated World jwks_url invalidates cached PlaceRead immediately",
       %{auth_signer: auth_signer} do
    bytes = "jwks-rotation-blob"
    blake3 = upload_blob(auth_signer, bytes)
    old_keys = generate_world_keypair()
    new_keys = generate_world_keypair()
    manifest_hash = String.duplicate("ef", 32)

    FederatedWorlds.install_test_world!(
      %{
        issuer: @federated_iss,
        jwks_url: "https://world.site-a.example/jwks-v1.json",
        place_hashes_base_url: "https://world.site-a.example"
      },
      %{old_keys.kid => old_keys.verify_signer}
    )

    PlaceHashCache.put_federated(@federated_iss, "fed-room-rot", 1, manifest_hash, [blake3])

    old_token =
      federated_place_read_token(old_keys.sign_signer, @federated_iss,
        room_id: "fed-room-rot",
        manifest_blake3: manifest_hash
      )

    assert response(
             build_conn()
             |> put_req_header("x-alchemy-place-read", old_token)
             |> get("/api/v1/blobs/#{blake3}"),
             200
           ) == bytes

    # Rotate jwks_url to v2 with new key -> old cached verification must fail immediately
    FederatedWorlds.install_test_world!(
      %{
        issuer: @federated_iss,
        jwks_url: "https://world.site-a.example/jwks-v2.json",
        place_hashes_base_url: "https://world.site-a.example"
      },
      %{new_keys.kid => new_keys.verify_signer}
    )

    assert %{"error" => "invalid_federated_place_read"} =
             build_conn()
             |> put_req_header("x-alchemy-place-read", old_token)
             |> get("/api/v1/blobs/#{blake3}")
             |> json_response(401)
  end

  test "federated blob read returns 403 without 302 redirect when cas_backend is :s3",
       %{auth_signer: auth_signer} do
    bytes = "s3-no-redirect-blob"
    blake3 = upload_blob(auth_signer, bytes)
    prev_backend = Application.get_env(:assets, :cas_backend)

    on_exit(fn ->
      Application.put_env(:assets, :cas_backend, prev_backend)
    end)

    Application.put_env(:assets, :public_read_blake3s, [blake3])
    Application.put_env(:assets, :cas_backend, :s3)

    conn = build_conn() |> get("/api/v1/blobs/#{blake3}")
    assert %{"error" => "forbidden"} = json_response(conn, 403)
    assert get_resp_header(conn, "location") == []
  end

  test "unauthenticated blob GET enforces IP rate limit (blob_get_unauth)",
       %{auth_signer: auth_signer} do
    bytes = "rate-limited-public-blob"
    blake3 = upload_blob(auth_signer, bytes)
    Application.put_env(:assets, :public_read_blake3s, [blake3])

    prev_rl = Application.get_env(:assets, Assets.RateLimit)

    on_exit(fn ->
      Application.put_env(:assets, Assets.RateLimit, prev_rl)
    end)

    tight_limits =
      prev_rl
      |> Keyword.get(:limits, %{})
      |> Map.put(:blob_get_unauth, %{ip: %{limit: 2, period_ms: 60_000}})

    Application.put_env(:assets, Assets.RateLimit, Keyword.put(prev_rl, :limits, tight_limits))
    remote_ip = {198, 51, 100, System.unique_integer([:positive]) |> rem(200) |> Kernel.+(10)}

    assert response(%{build_conn() | remote_ip: remote_ip} |> get("/api/v1/blobs/#{blake3}"), 200) ==
             bytes

    assert response(%{build_conn() | remote_ip: remote_ip} |> get("/api/v1/blobs/#{blake3}"), 200) ==
             bytes

    throttled = %{build_conn() | remote_ip: remote_ip} |> get("/api/v1/blobs/#{blake3}")
    assert throttled.status == 429
  end

  test "FederatedWorlds.validate_url/1 rejects non-HTTPS, private IPs, and reserved TLDs" do
    assert {:ok, "https://world.site-a.example/.well-known/jwks.json"} =
             FederatedWorlds.validate_url("https://WORLD.SITE-A.EXAMPLE/.well-known/jwks.json")

    rejected = [
      "http://world.site-a.example/.well-known/jwks.json",
      "https://127.0.0.1/.well-known/jwks.json",
      "https://192.168.1.10/.well-known/jwks.json",
      "https://[::1]/.well-known/jwks.json",
      "https://localhost/.well-known/jwks.json",
      "https://world.local/.well-known/jwks.json",
      "https://world.internal/.well-known/jwks.json",
      "https://world.lan/.well-known/jwks.json",
      "https://1.0.0.127.in-addr.arpa/.well-known/jwks.json",
      "https://user:pass@world.site-a.example/.well-known/jwks.json",
      "https://world.site-a.example/.well-known/jwks.json?x=1",
      "https://world.site-a.example/../secret"
    ]

    for url <- rejected do
      assert {:error, :invalid_federated_url} = FederatedWorlds.validate_url(url),
             "expected reject for #{inspect(url)}"
    end
  end
end
