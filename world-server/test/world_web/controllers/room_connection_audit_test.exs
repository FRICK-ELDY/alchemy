defmodule WorldWeb.RoomConnectionAuditTest do
  @moduledoc """
  x014c: `POST /api/v1/rooms/:room_id/tokens` writes exactly one connection-metadata audit
  row on success, none on 401 / 403 / 422, and returns no credentials when the write fails.
  """
  use WorldWeb.ConnCase, async: false

  alias World.Audit.ConnectionAuditLog, as: Log
  alias World.MtlsIssuer
  alias World.Repo
  alias World.TestAuthHelpers
  alias World.Token

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @adult "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @minor "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    previous_proxies = Application.get_env(:world, :trusted_proxies, [])
    on_exit(fn -> Application.put_env(:world, :trusted_proxies, previous_proxies) end)
    %{signer: signer}
  end

  defp as(conn, signer, sub, opts \\ []),
    do: TestAuthHelpers.put_auth(conn, signer, sub, opts)

  defp spk, do: Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)

  defp create_room!(signer, room_id, rating \\ nil) do
    params = %{room_id: room_id, visibility: "public"}
    params = if rating, do: Map.put(params, :content_rating, rating), else: params

    build_conn()
    |> as(signer, @owner)
    |> post("/api/v1/rooms", params)
    |> json_response(201)
  end

  defp peer(conn, ip_tuple, port) do
    conn
    |> Map.put(:remote_ip, ip_tuple)
    |> Plug.Test.put_peer_data(%{address: ip_tuple, port: port, ssl_cert: nil})
  end

  defp token_post(conn, room_id, params),
    do: post(conn, "/api/v1/rooms/#{room_id}/tokens", params)

  defp rows(user, room_id) do
    now = DateTime.utc_now()

    {:ok, rows} =
      Log.list_with_network_meta(
        user,
        room_id,
        DateTime.add(now, -3600, :second),
        DateTime.add(now, 3600, :second)
      )

    rows
  end

  defp total_rows do
    %{rows: [[n]]} = Repo.query!("SELECT COUNT(*) FROM connection_audit_logs")
    n
  end

  test "success writes exactly one row with the issued Token's metadata", %{signer: signer} do
    create_room!(signer, "audit-ok", "adult_social")
    session_pub = spk()

    body =
      build_conn()
      |> peer({203, 0, 113, 9}, 54_321)
      |> as(signer, @adult)
      |> token_post("audit-ok", %{role: "guest", session_pub: session_pub})
      |> json_response(200)

    assert {:ok, claims} = Token.verify(body["token"])

    assert [row] = rows(@adult, "audit-ok")
    assert row.user_id == @adult
    assert row.room_id == "audit-ok"
    assert row.room_jti == claims["jti"]
    assert row.session_pub_spk == session_pub
    assert row.session_pub_spk == claims["cnf"]["spk"]
    assert row.room_key_epoch == body["room_key_epoch"]
    assert row.content_rating == "adult_social"
    assert row.client_ip == "203.0.113.9"
    assert row.client_port == 54_321
    assert row.cert_fingerprint == nil

    # The row carries the issued Room Token's own validity, second for second.
    assert DateTime.to_unix(row.allocated_at) == claims["iat"]
    assert DateTime.to_unix(row.expires_at) == claims["exp"]
    # Joken stamps `iat` / `exp` with separate clock reads: allow one second across a boundary.
    assert abs(claims["exp"] - claims["iat"] - body["expires_in"]) <= 1
  end

  test "stored row never contains the room key, raw Token or Allocation Token", %{signer: signer} do
    create_room!(signer, "audit-secret")

    body =
      build_conn()
      |> as(signer, @adult)
      |> token_post("audit-secret", %{role: "guest", session_pub: spk()})
      |> json_response(200)

    %{rows: db_rows} = Repo.query!("SELECT * FROM connection_audit_logs")
    flat = db_rows |> List.flatten() |> Enum.map_join("\n", &to_string/1)

    refute flat =~ body["room_key"]
    refute flat =~ body["token"]
    refute flat =~ body["allocation_token"]
  end

  test "a re-issue with a different session_pub is a separate row; window returns all",
       %{signer: signer} do
    create_room!(signer, "audit-reissue")
    spk_a = spk()
    spk_b = spk()

    for pub <- [spk_a, spk_b] do
      build_conn()
      |> as(signer, @adult)
      |> token_post("audit-reissue", %{role: "guest", session_pub: pub})
      |> json_response(200)
    end

    result = rows(@adult, "audit-reissue")
    assert length(result) == 2
    assert result |> Enum.map(& &1.session_pub_spk) |> Enum.sort() == Enum.sort([spk_a, spk_b])
    assert length(result |> Enum.map(& &1.room_jti) |> Enum.uniq()) == 2

    now = DateTime.utc_now()

    assert {:ok, attributed} =
             Log.list_issuances(
               @adult,
               "audit-reissue",
               DateTime.add(now, -60, :second),
               DateTime.add(now, 60, :second)
             )

    assert length(attributed) == 2
  end

  describe "no row on rejected requests" do
    test "401 (no Bearer)", %{signer: signer} do
      create_room!(signer, "audit-401")

      build_conn()
      |> token_post("audit-401", %{role: "guest", session_pub: spk()})
      |> json_response(401)

      assert total_rows() == 0
    end

    test "403 (minor × nsfw)", %{signer: signer} do
      create_room!(signer, "audit-403", "nsfw")

      build_conn()
      |> as(signer, @minor, age_tier: "minor")
      |> token_post("audit-403", %{role: "guest", session_pub: spk()})
      |> json_response(403)

      assert total_rows() == 0
    end

    test "403 (stale Terms version)", %{signer: signer} do
      create_room!(signer, "audit-tos")

      build_conn()
      |> as(signer, @adult, tos_version: "2020-01-01")
      |> token_post("audit-tos", %{role: "guest", session_pub: spk()})
      |> json_response(403)

      assert total_rows() == 0
    end

    test "422 (invalid session_pub)", %{signer: signer} do
      create_room!(signer, "audit-422")

      build_conn()
      |> as(signer, @adult)
      |> token_post("audit-422", %{role: "guest", session_pub: "not-32-bytes"})
      |> json_response(422)

      assert total_rows() == 0
    end

    test "404 (unknown room)", %{signer: signer} do
      build_conn()
      |> as(signer, @adult)
      |> token_post("audit-missing", %{role: "guest", session_pub: spk()})
      |> json_response(404)

      assert total_rows() == 0
    end
  end

  describe "client origin" do
    test "behind a trusted proxy the forwarded IP is used and the port is nil",
         %{signer: signer} do
      create_room!(signer, "audit-proxy")
      Application.put_env(:world, :trusted_proxies, ["127.0.0.1"])

      build_conn()
      |> peer({127, 0, 0, 1}, 41_000)
      |> Plug.Conn.put_req_header("cf-connecting-ip", "198.51.100.7")
      |> as(signer, @adult)
      |> token_post("audit-proxy", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [row] = rows(@adult, "audit-proxy")
      assert row.client_ip == "198.51.100.7"
      assert row.client_port == nil
    end

    test "forged forwarding headers from an untrusted peer are ignored (IP) and drop the port", %{
      signer: signer
    } do
      create_room!(signer, "audit-forged")
      Application.put_env(:world, :trusted_proxies, ["127.0.0.1"])

      build_conn()
      |> peer({203, 0, 113, 5}, 40_000)
      |> Plug.Conn.put_req_header("cf-connecting-ip", "198.51.100.99")
      |> Plug.Conn.put_req_header("x-forwarded-for", "198.51.100.98")
      |> as(signer, @adult)
      |> token_post("audit-forged", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [row] = rows(@adult, "audit-forged")
      assert row.client_ip == "203.0.113.5"
      # Forwarding headers without a trusted proxy peer: never attribute the peer port either.
      assert row.client_port == nil
    end

    test "a trusted-proxy peer that forwards no client header never yields a port",
         %{signer: signer} do
      create_room!(signer, "audit-proxy-bare")
      Application.put_env(:world, :trusted_proxies, ["127.0.0.1"])

      build_conn()
      |> peer({127, 0, 0, 1}, 41_001)
      |> as(signer, @adult)
      |> token_post("audit-proxy-bare", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [row] = rows(@adult, "audit-proxy-bare")
      # Resolved IP falls back to the proxy itself, but its source port is not the client's.
      assert row.client_ip == "127.0.0.1"
      assert row.client_port == nil
    end

    test "forwarding headers from a non-proxy peer (proxy misconfig) drop the port",
         %{signer: signer} do
      create_room!(signer, "audit-misconf")

      build_conn()
      |> peer({203, 0, 113, 6}, 40_006)
      |> Plug.Conn.put_req_header("x-forwarded-for", "198.51.100.1")
      |> as(signer, @adult)
      |> token_post("audit-misconf", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [row] = rows(@adult, "audit-misconf")
      # Header ignored for the IP (peer is not trusted) and no port is attributed.
      assert row.client_ip == "203.0.113.6"
      assert row.client_port == nil
    end

    test "an invalid peer port is stored as nil", %{signer: signer} do
      create_room!(signer, "audit-noport")

      build_conn()
      |> peer({127, 0, 0, 1}, 70_000)
      |> as(signer, @adult)
      |> token_post("audit-noport", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [row] = rows(@adult, "audit-noport")
      assert row.client_port == nil
      assert row.client_ip == "127.0.0.1"
    end
  end

  describe "fail-closed write" do
    test "a failed audit write returns no credentials (503)", %{signer: signer} do
      create_room!(signer, "audit-fail")
      # SQLite DDL is transactional, so the Sandbox rollback restores the table.
      Repo.query!("DROP TABLE connection_audit_logs")
      errors_before = World.Metrics.get(:token_issue_errors_total)

      conn =
        build_conn()
        |> as(signer, @adult)
        |> token_post("audit-fail", %{role: "guest", session_pub: spk()})

      assert body = json_response(conn, 503)
      assert body == %{"error" => "audit_log_unavailable"}

      for key <- ~w(token allocation_token room_key room_key_epoch mtls) do
        refute Map.has_key?(body, key)
      end

      # A failed audit write is a server-side issue failure (counted, unlike authz rejects).
      assert World.Metrics.get(:token_issue_errors_total) == errors_before + 1
    end
  end

  describe "log output" do
    setup do
      previous = Logger.level()
      Logger.configure(level: :info)
      on_exit(fn -> Logger.configure(level: previous) end)
    end

    test "neither success nor failure logs the room key, raw Token or Allocation Token",
         %{signer: signer} do
      create_room!(signer, "audit-log")

      success =
        ExUnit.CaptureLog.with_log(fn ->
          build_conn()
          |> as(signer, @adult)
          |> token_post("audit-log", %{role: "guest", session_pub: spk()})
          |> json_response(200)
        end)

      {body, ok_log} = success
      assert ok_log =~ "room token issued"
      refute ok_log =~ body["room_key"]
      refute ok_log =~ body["token"]
      refute ok_log =~ body["allocation_token"]

      Repo.query!("DROP TABLE connection_audit_logs")

      {_conn, fail_log} =
        ExUnit.CaptureLog.with_log(fn ->
          build_conn()
          |> as(signer, @adult)
          |> token_post("audit-log", %{role: "guest", session_pub: spk()})
        end)

      assert fail_log =~ "connection audit log insert failed"
      refute fail_log =~ body["room_key"]
      refute fail_log =~ "Bearer"
    end
  end

  describe "case snapshot" do
    test "report_snapshot of an issuance carries no IP / port / fingerprint", %{signer: signer} do
      create_room!(signer, "audit-case")

      build_conn()
      |> peer({203, 0, 113, 77}, 50_505)
      |> as(signer, @adult)
      |> token_post("audit-case", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [full] = rows(@adult, "audit-case")
      assert full.client_ip == "203.0.113.77"

      snapshot = Log.report_snapshot(full)
      refute inspect(snapshot) =~ "203.0.113.77"
      refute inspect(snapshot) =~ "50505"

      assert Enum.sort(Map.keys(snapshot)) ==
               Enum.sort(
                 ~w(user_id room_id room_jti session_pub_spk room_key_epoch allocated_at expires_at)a
               )
    end
  end

  describe "mTLS fingerprint" do
    setup do
      # Short path under the OS tmp dir: with ExUnit `tmp_dir` the long test-name directory made
      # Git-for-Windows openssl fail to open the key / cert output paths (observed locally).
      tmp = Path.join(System.tmp_dir!(), "wca-#{System.unique_integer([:positive])}")
      File.mkdir_p!(tmp)
      on_exit(fn -> File.rm_rf(tmp) end)
      openssl = find_openssl()
      {ca_cert, ca_key} = make_ca(tmp, openssl)

      Application.put_env(:world, :mtls_ca_cert_path, ca_cert)
      Application.put_env(:world, :mtls_ca_key_path, ca_key)
      Application.put_env(:world, :mtls_work_dir, Path.join(tmp, "work"))
      Application.put_env(:world, :openssl_bin, openssl)

      on_exit(fn ->
        Application.delete_env(:world, :mtls_ca_cert_path)
        Application.delete_env(:world, :mtls_ca_key_path)
        Application.delete_env(:world, :mtls_work_dir)
        Application.delete_env(:world, :openssl_bin)
        MtlsIssuer.clear_detect_cache()
      end)

      %{csr: make_csr(tmp, openssl)}
    end

    test "the issued certificate's fingerprint is linked to the audit row",
         %{signer: signer, csr: csr} do
      create_room!(signer, "audit-mtls")

      body =
        build_conn()
        |> as(signer, @adult)
        |> token_post("audit-mtls", %{role: "guest", session_pub: spk(), csr_pem: csr})
        |> json_response(200)

      assert cert_pem = body["mtls"]["client_cert_pem"]
      assert {:ok, fingerprint} = MtlsIssuer.cert_fingerprint(cert_pem)

      assert [row] = rows(@adult, "audit-mtls")
      assert row.cert_fingerprint == fingerprint
      # The fingerprint is audit-only: not part of the HTTP response.
      refute inspect(body) =~ fingerprint
    end

    test "a failed audit write returns no mtls certificate either", %{signer: signer, csr: csr} do
      create_room!(signer, "audit-mtls-fail")
      Repo.query!("DROP TABLE connection_audit_logs")

      body =
        build_conn()
        |> as(signer, @adult)
        |> token_post("audit-mtls-fail", %{role: "guest", session_pub: spk(), csr_pem: csr})
        |> json_response(503)

      assert body == %{"error" => "audit_log_unavailable"}
    end

    test "without a CSR the fingerprint is nil", %{signer: signer} do
      create_room!(signer, "audit-nomtls")

      build_conn()
      |> as(signer, @adult)
      |> token_post("audit-nomtls", %{role: "guest", session_pub: spk()})
      |> json_response(200)

      assert [row] = rows(@adult, "audit-nomtls")
      assert row.cert_fingerprint == nil
    end
  end

  defp find_openssl do
    [
      System.get_env("OPENSSL_BIN"),
      "openssl",
      "C:/Program Files/Git/usr/bin/openssl.exe",
      "C:/Program Files/OpenSSL-Win64/bin/openssl.exe"
    ]
    |> Enum.reject(&is_nil/1)
    |> Enum.find(fn bin ->
      try do
        match?({_, 0}, System.cmd(bin, ["version"], stderr_to_stdout: true))
      rescue
        _ -> false
      end
    end) || flunk("openssl not found (set OPENSSL_BIN)")
  end

  defp make_ca(tmp, openssl) do
    key = Path.join(tmp, "ca-key.pem")
    cert = Path.join(tmp, "ca-cert.pem")

    {_, 0} =
      System.cmd(
        openssl,
        ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", cert] ++
          ["-days", "1", "-subj", "/CN=alchemy-test-client-ca"],
        stderr_to_stdout: true
      )

    {cert, key}
  end

  defp make_csr(tmp, openssl) do
    key = Path.join(tmp, "client.key.pem")
    csr = Path.join(tmp, "client.csr.pem")

    {_, 0} =
      System.cmd(
        openssl,
        ["req", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", csr] ++
          ["-subj", "/CN=ignored"],
        stderr_to_stdout: true
      )

    File.read!(csr)
  end
end
