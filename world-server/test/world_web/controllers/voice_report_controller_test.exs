defmodule WorldWeb.VoiceReportControllerTest do
  @moduledoc """
  x0153: `POST /api/v1/moderation/voice_reports` end to end (real `voice-report-intake` Port,
  real Ed25519, issuance ledger rows, Local quarantine store).
  """
  use WorldWeb.ConnCase, async: false

  alias World.Audit.ConnectionAuditLog, as: Log
  alias World.Moderation.{ClipStore, VerifySlots, VoiceReports}
  alias World.Repo
  alias World.TestAuthHelpers
  alias World.TestVoiceClip, as: Clip

  @room "voice-room-1"
  @reporter "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @target "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @third "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"
  @path "/api/v1/moderation/voice_reports"

  @env_keys [
    :voice_report_clip_dir,
    :voice_report_clip_store,
    :voice_report_max_body_bytes,
    :voice_report_verify_concurrency
  ]

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()

    previous = Enum.map(@env_keys, &{&1, Application.fetch_env(:world, &1)})
    dir = Path.join(System.tmp_dir!(), "vr-clips-#{System.unique_integer([:positive])}")
    Application.put_env(:world, :voice_report_clip_dir, dir)
    Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)

    on_exit(fn ->
      File.rm_rf(dir)

      for {key, prev} <- previous do
        case prev do
          {:ok, value} -> Application.put_env(:world, key, value)
          :error -> Application.delete_env(:world, key)
        end
      end
    end)

    %{signer: signer, dir: dir, rkp: Clip.keypair(), tkp: Clip.keypair()}
  end

  # -- fake stores ------------------------------------------------------------------------

  defmodule UndeletableStore do
    @moduledoc "Object delete always fails (retry / pending_delete paths)."
    @behaviour World.Moderation.ClipStore
    alias World.Moderation.ClipStore

    def put(key, bytes), do: ClipStore.Local.put(key, bytes)
    def get(key), do: ClipStore.Local.get(key)
    def delete(_key), do: {:error, {:backend, :down}}
  end

  defmodule FailingStore do
    @moduledoc "Every put fails (store down)."
    @behaviour World.Moderation.ClipStore
    def put(_key, _bytes), do: {:error, {:backend, :down}}
    def get(_key), do: {:error, :not_found}
    def delete(_key), do: :ok
  end

  defmodule PurgingStore do
    @moduledoc "Deletes the case row while the object is being written (purge mid-flight)."
    @behaviour World.Moderation.ClipStore
    alias World.Moderation.ClipStore

    def put(key, bytes) do
      World.Repo.query!("DELETE FROM voice_reports")
      ClipStore.Local.put(key, bytes)
    end

    def get(key), do: ClipStore.Local.get(key)
    def delete(key), do: ClipStore.Local.delete(key)
  end

  defmodule PurgedUndeletableStore do
    @moduledoc "Row deleted mid-flight (purge) AND the object delete fails (orphan race)."
    @behaviour World.Moderation.ClipStore
    alias World.Moderation.ClipStore

    def put(key, bytes) do
      World.Repo.query!("DELETE FROM voice_reports")
      ClipStore.Local.put(key, bytes)
    end

    def get(key), do: ClipStore.Local.get(key)
    def delete(_key), do: {:error, {:backend, :down}}
  end

  defmodule ClosedUndeletableStore do
    @moduledoc "Case closed mid-flight (operator close) AND the object delete fails."
    @behaviour World.Moderation.ClipStore
    alias World.Moderation.ClipStore

    def put(key, bytes) do
      World.Repo.query!("UPDATE voice_reports SET closed_at = '2026-01-01T00:00:00Z'")
      ClipStore.Local.put(key, bytes)
    end

    def get(key), do: ClipStore.Local.get(key)
    def delete(_key), do: {:error, {:backend, :down}}
  end

  defmodule RetombstoningStore do
    @moduledoc """
    A concurrent identical retry re-tombstones the key (revision bump) while the sweep is
    deleting the object.
    """
    @behaviour World.Moderation.ClipStore
    alias World.Moderation.ClipStore

    def put(key, bytes), do: ClipStore.Local.put(key, bytes)
    def get(key), do: ClipStore.Local.get(key)

    def delete(key) do
      # Same upsert statement as `VoiceReports.record_tombstone/2`.
      World.Repo.query!(
        "INSERT INTO voice_report_clip_tombstones (clip_key, reason, attempts, created_at) " <>
          "VALUES (?, 'closed_mid_flight', 1, '2026-01-02T00:00:00Z') " <>
          "ON CONFLICT (clip_key) DO UPDATE SET revision = revision + 1, " <>
          "reason = excluded.reason, last_attempt_at = NULL",
        [key]
      )

      ClipStore.Local.delete(key)
    end
  end

  # -- helpers --------------------------------------------------------------------------

  defp spk({pub, _priv}), do: Base.url_encode64(pub, padding: false)

  defp seed!(sub, kp, epoch, opts \\ []) do
    now = DateTime.utc_now()

    :ok =
      Log.record(%{
        user_id: sub,
        room_id: Keyword.get(opts, :room, @room),
        room_jti: "jti-#{System.unique_integer([:positive])}",
        session_pub_spk: spk(kp),
        room_key_epoch: epoch,
        client_ip: "203.0.113.1",
        client_port: 40_000,
        content_rating: "adult_social",
        allocated_at: DateTime.add(now, Keyword.get(opts, :from, -600), :second),
        expires_at: DateTime.add(now, Keyword.get(opts, :to, 3_600), :second)
      })
  end

  defp seed_both!(rkp, tkp, epoch \\ 3) do
    seed!(@reporter, rkp, epoch)
    seed!(@target, tkp, epoch)
  end

  defp ts_base, do: System.system_time(:millisecond) - 30_000

  defp query(overrides) do
    Map.merge(
      %{
        room_id: @room,
        target_sub: @target,
        reason: "grooming_minor",
        request_id: "req-auto-#{System.unique_integer([:positive])}"
      },
      Map.new(overrides)
    )
  end

  defp report(conn, signer, body, overrides \\ %{}, sub \\ @reporter) do
    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> put_req_header("content-type", "application/octet-stream")
    |> post(@path <> "?" <> URI.encode_query(query(overrides)), body)
  end

  defp count(table) do
    %{rows: [[n]]} = Repo.query!("SELECT COUNT(*) FROM #{table}")
    n
  end

  defp stored_objects(dir) do
    case File.ls(dir) do
      {:ok, files} -> files
      {:error, _} -> []
    end
  end

  defp assert_refused(conn, status, error, dir) do
    assert %{"error" => ^error} = json_response(conn, status)
    assert count("voice_reports") == 0
    assert stored_objects(dir) == []
  end

  # Reporter's clock `offset_ms` behind, target's `offset_ms` ahead of the server.
  defp skewed_body(rkp, tkp, offset_ms) do
    base = ts_base()
    rctx = Clip.ctx(@room, @reporter, rkp, 3)
    tctx = Clip.ctx(@room, @target, tkp, 3)

    Clip.encode_clip(@room, [
      Clip.stream(rctx, Clip.signed_frames(rctx, 1, 2, base - offset_ms)),
      Clip.stream(tctx, Clip.signed_frames(tctx, 1, 2, base + offset_ms))
    ])
  end

  defp two_party_clip(rkp, tkp, opts \\ []) do
    epoch = Keyword.get(opts, :epoch, 3)
    base = Keyword.get(opts, :ts_base, ts_base())
    rctx = Clip.ctx(@room, @reporter, rkp, epoch)
    tctx = Clip.ctx(@room, @target, tkp, epoch)
    rframes = Clip.signed_frames(rctx, 1, 5, base)
    tframes = Clip.signed_frames(tctx, 1, 5, base)

    {rctx, tctx, rframes, tframes}
  end

  # -- positive paths ---------------------------------------------------------------------

  describe "accepted" do
    test "201: valid signed clip is stored (DB + quarantine) with metadata only",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, tctx, rframes, tframes} = two_party_clip(rkp, tkp)

      body =
        Clip.encode_clip(@room, [
          Clip.stream(rctx, rframes, [Clip.checkpoint(rctx, rframes)]),
          Clip.stream(tctx, tframes, [Clip.checkpoint(tctx, tframes)])
        ])

      assert %{"report" => report} =
               conn |> report(signer, body, %{request_id: "req-ok-0001"}) |> json_response(201)

      assert report["status"] == "accepted"
      assert report["has_clip"] == true
      assert report["integrity"] == "verified"
      assert report["frame_count"] == 10
      assert report["verified_frames"] == 10
      assert report["checkpoints_verified"] == 2
      assert report["missing_frames"] == 0
      assert report["clip_bytes"] == byte_size(body)
      refute Map.has_key?(report, "attribution")

      assert count("voice_reports") == 1
      assert [object] = stored_objects(dir)
      assert File.read!(Path.join(dir, object)) == body

      # No IP / port / fingerprint reaches the case row.
      %{rows: [[snapshot]]} = Repo.query!("SELECT attribution FROM voice_reports")
      refute snapshot =~ "203.0.113.1"
      refute snapshot =~ "40000"
    end

    test "201: a report without audio creates no object", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)

      assert %{"report" => report} = conn |> report(signer, "") |> json_response(201)
      assert report["has_clip"] == false
      assert report["integrity"] == "none"
      assert count("voice_reports") == 1
      assert stored_objects(dir) == []
    end

    test "a clip with no checkpoint is accepted but never marked verified",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      assert %{"report" => report} = conn |> report(signer, body) |> json_response(201)
      assert report["integrity"] == "unverifiable"
      assert report["checkpoints_total"] == 0
      assert report["verified_frames"] == 0
    end

    test "a checkpoint with missing frames is reported incomplete (not verified)",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      checkpoint = Clip.checkpoint(rctx, rframes)

      body =
        Clip.encode_clip(@room, [Clip.stream(rctx, List.delete_at(rframes, 2), [checkpoint])])

      assert %{"report" => report} = conn |> report(signer, body) |> json_response(201)
      assert report["checkpoints_incomplete"] == 1
      assert report["checkpoints_verified"] == 0
      assert report["integrity"] != "verified"
      assert report["missing_frames"] >= 1
    end

    test "two session_pubs of one sender in the window are both accepted",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      rkp2 = Clip.keypair()
      seed_both!(rkp, tkp)
      seed!(@reporter, rkp2, 3)

      base = ts_base()
      ctx1 = Clip.ctx(@room, @reporter, rkp, 3)
      ctx2 = Clip.ctx(@room, @reporter, rkp2, 3)

      body =
        Clip.encode_clip(@room, [
          Clip.stream(ctx1, Clip.signed_frames(ctx1, 1, 3, base)),
          Clip.stream(ctx2, Clip.signed_frames(ctx2, 1, 3, base))
        ])

      assert %{"report" => %{"frame_count" => 6}} =
               conn |> report(signer, body) |> json_response(201)
    end

    test "two session_pubs of the target in the window are both accepted",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      tkp2 = Clip.keypair()
      seed_both!(rkp, tkp)
      seed!(@target, tkp2, 3)

      base = ts_base()
      rctx = Clip.ctx(@room, @reporter, rkp, 3)
      tctx1 = Clip.ctx(@room, @target, tkp, 3)
      tctx2 = Clip.ctx(@room, @target, tkp2, 3)

      body =
        Clip.encode_clip(@room, [
          Clip.stream(rctx, Clip.signed_frames(rctx, 1, 2, base)),
          Clip.stream(tctx1, Clip.signed_frames(tctx1, 1, 2, base)),
          Clip.stream(tctx2, Clip.signed_frames(tctx2, 1, 2, base))
        ])

      assert %{"report" => %{"frame_count" => 6}} =
               conn |> report(signer, body) |> json_response(201)
    end

    test "devices whose clocks are 200 s apart (within twice the 120 s skew) are accepted",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      assert conn |> report(signer, skewed_body(rkp, tkp, 100_000)) |> json_response(201)
    end

    test "a clip spanning more than the width limit plus twice the skew is refused",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)

      assert_refused(
        report(conn, signer, skewed_body(rkp, tkp, 200_000)),
        422,
        "clip_too_long",
        dir
      )
    end

    test "a clip of exactly the maximum width (3000 ticks) is accepted",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      base = ts_base()

      frames = [
        Clip.sign_frame(ctx, Clip.frame(1, tick: 0, ts_base: base)),
        Clip.sign_frame(ctx, Clip.frame(2, tick: 2_999, ts_base: base))
      ]

      body = Clip.encode_clip(@room, [Clip.stream(ctx, frames)])
      assert conn |> report(signer, body) |> json_response(201)
    end
  end

  # -- refusals -------------------------------------------------------------------------

  describe "refused (nothing stored)" do
    test "spoofed sender: target's sub signed with a key world never issued",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      rogue = Clip.keypair()
      ctx = Clip.ctx(@room, @target, rogue, 3)
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))])

      assert_refused(report(conn, signer, body), 422, "attribution_mismatch", dir)
    end

    test "tampered payload after signing", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      [f1 | rest] = Clip.signed_frames(ctx, 1, 3, ts_base())
      tampered = %{f1 | payload: :binary.copy(<<0xFF>>, 60)}
      body = Clip.encode_clip(@room, [Clip.stream(ctx, [tampered | rest])])

      assert_refused(report(conn, signer, body), 422, "invalid_signature", dir)
    end

    test "a sender that is neither reporter nor target", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      other = Clip.keypair()
      seed!(@third, other, 3)
      ctx = Clip.ctx(@room, @third, other, 3)
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))])

      assert_refused(report(conn, signer, body), 422, "foreign_sender", dir)
    end

    test "clip longer than 60 s", %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      base = ts_base()

      frames = [
        Clip.sign_frame(ctx, Clip.frame(1, tick: 0, ts_base: base)),
        Clip.sign_frame(ctx, Clip.frame(2, tick: 3_000, ts_base: base))
      ]

      body = Clip.encode_clip(@room, [Clip.stream(ctx, frames)])
      assert_refused(report(conn, signer, body), 422, "clip_too_long", dir)
    end

    test "reporter and target have no overlapping issuance", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed!(@reporter, rkp, 3, from: -7_200, to: -3_600)
      seed!(@target, tkp, 3, from: -600, to: 600)

      assert_refused(report(conn, signer, ""), 422, "no_shared_issuance", dir)
    end

    test "issuances of a different room_key_epoch are never matched", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed!(@reporter, rkp, 3)
      seed!(@target, tkp, 4)

      assert_refused(report(conn, signer, ""), 422, "no_shared_issuance", dir)
    end

    test "a stream signed under another epoch than the ledger row", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp, 3)
      # The ledger knows the key only under epoch 3; the clip claims (and signs) epoch 4.
      ctx = Clip.ctx(@room, @reporter, rkp, 4)
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))])

      assert_refused(report(conn, signer, body), 422, "attribution_mismatch", dir)
    end

    test "frame timestamps outside the issuance window", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      day_ago = System.system_time(:millisecond) - 86_400_000
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, day_ago))])

      assert_refused(report(conn, signer, body), 422, "timestamp_outside_issuance", dir)
    end

    test "checkpoint digest mismatch (all frames present, content differs)",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      checkpoint = Clip.checkpoint(rctx, rframes)

      # A correctly signed frame whose content differs from what the checkpoint covers.
      swapped =
        List.update_at(rframes, 2, fn f ->
          Clip.sign_frame(rctx, %{f | payload: :binary.copy(<<7>>, 60)})
        end)

      body = Clip.encode_clip(@room, [Clip.stream(rctx, swapped, [checkpoint])])
      assert_refused(report(conn, signer, body), 422, "checkpoint_digest_mismatch", dir)
    end

    test "duplicate seq is rejected by the intake Port", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      [f1 | _] = frames = Clip.signed_frames(ctx, 1, 3, ts_base())
      body = Clip.encode_clip(@room, [Clip.stream(ctx, [f1 | frames])])

      conn = report(conn, signer, body)
      assert %{"error" => "clip_rejected", "reason" => "duplicate_seq"} = json_response(conn, 422)
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
    end

    test "garbage body", %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      conn = report(conn, signer, :crypto.strong_rand_bytes(300))
      assert %{"error" => "clip_rejected"} = json_response(conn, 422)
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
    end

    test "room_id inside the clip differs from the query", %{
      conn: conn,
      signer: signer,
      dir: dir,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx("other-room", @reporter, rkp, 3)

      body =
        Clip.encode_clip("other-room", [
          Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))
        ])

      assert_refused(report(conn, signer, body), 422, "clip_room_mismatch", dir)
    end
  end

  describe "request validation / auth" do
    test "401 without Bearer", %{conn: conn} do
      conn =
        conn
        |> put_req_header("content-type", "application/octet-stream")
        |> post(@path <> "?" <> URI.encode_query(query(%{})), "")

      assert json_response(conn, 401)
      assert count("voice_reports") == 0
    end

    test "422 on bad query params", %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)

      for {overrides, error} <- [
            {%{request_id: "short"}, "invalid_request_id"},
            {%{request_id: "bad id with spaces"}, "invalid_request_id"},
            {%{reason: "because"}, "invalid_report_reason"},
            {%{target_sub: @reporter}, "invalid_target"},
            {%{target_sub: "bad sub!"}, "invalid_target"},
            {%{room_id: "../etc"}, "invalid_room_id"}
          ] do
        assert %{"error" => ^error} =
                 conn |> report(signer, "", overrides) |> json_response(422)
      end

      assert count("voice_reports") == 0
    end
  end

  describe "percent-encoded route spelling" do
    test "is deferred and authenticated exactly like the plain path (no parser reads the body)",
         %{conn: conn} do
      # If a generic parser saw this body first it would answer 400 (invalid JSON) before auth.
      conn =
        conn
        |> put_req_header("content-type", "application/json")
        |> post(
          "/api/v1/moderation/voice%5Freports?" <> URI.encode_query(query(%{})),
          "{not json"
        )

      assert json_response(conn, 401)
      assert conn.assigns[:raw_body] == nil
    end

    test "is rate limited like the plain path", %{signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      previous = Application.get_env(:world, World.RateLimit)
      two = %{limit: 2, period_ms: 60_000}
      high = %{limit: 10_000, period_ms: 60_000}
      limits = Map.put(Keyword.fetch!(previous, :limits), :voice_report, %{ip: high, user: two})
      Application.put_env(:world, World.RateLimit, Keyword.put(previous, :limits, limits))
      World.RateLimit.reset()

      on_exit(fn ->
        Application.put_env(:world, World.RateLimit, previous)
        World.RateLimit.reset()
      end)

      encoded = fn ->
        build_conn()
        |> TestAuthHelpers.put_auth(signer, @reporter)
        |> put_req_header("content-type", "application/octet-stream")
        |> post("/api/v1/moderation/voice%5Freports?" <> URI.encode_query(query(%{})), "")
      end

      assert encoded.() |> json_response(201)
      assert encoded.() |> json_response(201)
      assert encoded.() |> json_response(429)
    end
  end

  describe "rate limit" do
    test "429 per user before the body is read or parsed", %{
      signer: signer,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      previous = Application.get_env(:world, World.RateLimit)
      limits = Keyword.fetch!(previous, :limits)
      two = %{limit: 2, period_ms: 60_000}
      high = %{limit: 10_000, period_ms: 60_000}

      Application.put_env(
        :world,
        World.RateLimit,
        Keyword.put(previous, :limits, Map.put(limits, :voice_report, %{ip: high, user: two}))
      )

      World.RateLimit.reset()

      on_exit(fn ->
        Application.put_env(:world, World.RateLimit, previous)
        World.RateLimit.reset()
      end)

      for _ <- 1..2, do: assert(build_conn() |> report(signer, "") |> json_response(201))

      # Garbage that would be 422 if it reached the Port: 429 proves nothing was parsed.
      over = build_conn() |> report(signer, :crypto.strong_rand_bytes(256))
      assert %{"errors" => %{"detail" => "Too Many Requests"}} = json_response(over, 429)
      assert get_resp_header(over, "retry-after") != []
      assert count("voice_reports") == 2
    end
  end

  describe "bounded body" do
    test "413 on declared and actual size above the limit; nothing parsed or stored",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      Application.put_env(:world, :voice_report_max_body_bytes, 1_024)

      assert_refused(
        report(conn, signer, :binary.copy(<<1>>, 2_048)),
        413,
        "voice_report_too_large",
        dir
      )
    end

    test "the body is not cached for the generic parsers", %{
      conn: conn,
      signer: signer,
      rkp: rkp,
      tkp: tkp
    } do
      seed_both!(rkp, tkp)
      conn = report(conn, signer, "")
      assert conn.assigns[:raw_body] == nil
      assert json_response(conn, 201)
    end
  end

  describe "idempotency" do
    test "same request_id and content returns the same case; different content is 409",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      q = %{request_id: "req-idem-0001"}

      first = conn |> report(signer, body, q) |> json_response(201)
      again = build_conn() |> report(signer, body, q) |> json_response(201)
      assert first["report"]["report_id"] == again["report"]["report_id"]
      assert count("voice_reports") == 1

      # Same request_id, different content (audio-less) → conflict, original untouched.
      conflict = build_conn() |> report(signer, "", q)
      assert %{"error" => "request_id_conflict"} = json_response(conflict, 409)
      assert count("voice_reports") == 1
    end
  end

  describe "partial failure never returns accepted" do
    test "store down: 503, row stays pending; retry after recovery completes it",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      q = %{request_id: "req-partial-01"}

      Application.put_env(:world, :voice_report_clip_store, FailingStore)
      failed = conn |> report(signer, body, q)
      assert %{"error" => "voice_clip_store_unavailable"} = json_response(failed, 503)

      %{rows: [[status]]} = Repo.query!("SELECT status FROM voice_reports")
      assert status == "pending"
      assert stored_objects(dir) == []

      Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)
      ok = build_conn() |> report(signer, body, q) |> json_response(201)
      assert ok["report"]["status"] == "accepted"
      assert count("voice_reports") == 1
      assert [_] = stored_objects(dir)
    end

    test "a stale pending case is claimed by purge: a retry then gets report_closed, not 201",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      q = %{request_id: "req-stale-01"}

      Application.put_env(:world, :voice_report_clip_store, FailingStore)
      assert conn |> report(signer, body, q) |> json_response(503)
      Repo.query!("UPDATE voice_reports SET created_at = '2000-01-01T00:00:00Z'")

      # The object delete fails, so the (claimed = closed) row survives this sweep.
      Application.put_env(:world, :voice_report_clip_store, UndeletableStore)
      assert {:ok, %{deleted: 0, failed: 1}} = VoiceReports.purge()

      assert %{rows: [["pending", closed_at]]} =
               Repo.query!("SELECT status, closed_at FROM voice_reports")

      assert is_binary(closed_at)

      # A retry arriving after the claim can never flip it to accepted.
      Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)
      retry = build_conn() |> report(signer, body, q)
      assert %{"error" => "report_closed"} = json_response(retry, 409)
      assert stored_objects(dir) == []

      assert {:ok, %{deleted: 1, failed: 0}} = VoiceReports.purge()
      assert count("voice_reports") == 0
    end

    test "a pending case that was accepted before the claim is left alone by purge",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      assert conn |> report(signer, body) |> json_response(201)

      # Older than the pending grace (1 h) but inside retention: only the stale-pending rule
      # could take it, and it is `accepted`, so purge must not touch it.
      Repo.query!("UPDATE voice_reports SET created_at = ?", [
        Calendar.strftime(
          DateTime.add(DateTime.utc_now(), -86_400, :second),
          "%Y-%m-%dT%H:%M:%SZ"
        )
      ])

      assert {:ok, %{deleted: 0, failed: 0}} = VoiceReports.purge()
      assert count("voice_reports") == 1
      assert [_] = stored_objects(dir)
    end
  end

  describe "verification concurrency cap" do
    test "503 verification_busy + retry-after while all slots are taken",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      Application.put_env(:world, :voice_report_verify_concurrency, 1)
      assert :ok = VerifySlots.acquire()
      on_exit(fn -> VerifySlots.release() end)

      conn = report(conn, signer, body)
      assert %{"error" => "verification_busy"} = json_response(conn, 503)
      assert get_resp_header(conn, "retry-after") == ["2"]
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
    end
  end

  describe "clip bound to the shared epoch and time" do
    test "a past co-presence in another epoch does not vouch for a stream of an unshared epoch",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      # Both were in the room once (epoch 1) ...
      seed!(@reporter, rkp, 1, from: -7_200, to: -3_600)
      seed!(@target, tkp, 1, from: -7_200, to: -3_600)
      # ... but only the reporter holds a current Token (epoch 50): the target never shared it.
      seed!(@reporter, rkp, 50)

      ctx = Clip.ctx(@room, @reporter, rkp, 50)
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))])

      assert_refused(report(conn, signer, body), 422, "no_shared_issuance", dir)
    end

    test "frames outside the overlap of reporter and target (even inside the sender's own row)",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      # Reporter's Token spans the whole period; the target held theirs only an hour ago.
      seed!(@reporter, rkp, 3, from: -7_200, to: 3_600)
      seed!(@target, tkp, 3, from: -7_200, to: -3_600)

      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))])

      assert_refused(report(conn, signer, body), 422, "timestamp_outside_issuance", dir)
    end

    test "frames inside the overlap are accepted", %{
      conn: conn,
      signer: signer,
      rkp: rkp,
      tkp: tkp
    } do
      seed!(@reporter, rkp, 3, from: -7_200, to: 3_600)
      seed!(@target, tkp, 3, from: -7_200, to: 3_600)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      body = Clip.encode_clip(@room, [Clip.stream(ctx, Clip.signed_frames(ctx, 1, 3, ts_base()))])

      assert conn |> report(signer, body) |> json_response(201)
    end
  end

  describe "integrity" do
    test "a seq gap between two verified checkpoints is never reported as verified",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      base = ts_base()
      first = Clip.signed_frames(ctx, 1, 3, base)
      # seq 4..5 never submitted (a real gap), then a second complete span.
      second = Clip.signed_frames(ctx, 6, 8, base)

      body =
        Clip.encode_clip(@room, [
          Clip.stream(ctx, first ++ second, [
            Clip.checkpoint(ctx, first),
            Clip.checkpoint(ctx, second)
          ])
        ])

      assert %{"report" => report} = conn |> report(signer, body) |> json_response(201)
      assert report["checkpoints_verified"] == 2
      assert report["missing_frames"] == 2
      assert report["integrity"] == "partial"
    end

    test "a checkpoint whose frames are all absent keeps the clip from being verified",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      ctx = Clip.ctx(@room, @reporter, rkp, 3)
      base = ts_base()
      first = Clip.signed_frames(ctx, 1, 3, base)
      absent = Clip.signed_frames(ctx, 4, 6, base)

      body =
        Clip.encode_clip(@room, [
          Clip.stream(ctx, first, [Clip.checkpoint(ctx, first), Clip.checkpoint(ctx, absent)])
        ])

      assert %{"report" => report} = conn |> report(signer, body) |> json_response(201)
      assert report["checkpoints_incomplete"] == 1
      assert report["integrity"] != "verified"
    end
  end

  describe "close / purge races" do
    test "a case purged while its object is written leaves no orphan object and is not accepted",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      Application.put_env(:world, :voice_report_clip_store, PurgingStore)
      conn = report(conn, signer, body)
      assert json_response(conn, 503)
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
    end

    test "purged mid-flight and the object delete fails: a tombstone is kept and the sweep removes the object",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      Application.put_env(:world, :voice_report_clip_store, PurgedUndeletableStore)
      assert json_response(report(conn, signer, body), 503)

      # No row any more, yet the object is still there: only the tombstone can find it.
      assert count("voice_reports") == 0
      assert [object] = stored_objects(dir)
      assert count("voice_report_clip_tombstones") == 1

      assert %{rows: [[key, "row_gone", 1, nil]]} =
               Repo.query!(
                 "SELECT clip_key, reason, attempts, last_attempt_at FROM voice_report_clip_tombstones"
               )

      assert key == "voice_reports/" <> object

      # Delete keeps failing: the tombstone stays and counts the attempt.
      assert {:ok, %{orphans_deleted: 0, orphans_failed: 1}} = VoiceReports.purge()
      assert [_] = stored_objects(dir)

      assert %{rows: [[2, last_attempt_at]]} =
               Repo.query!("SELECT attempts, last_attempt_at FROM voice_report_clip_tombstones")

      assert is_binary(last_attempt_at)

      # Store recovers: the next sweep deletes the object and the tombstone.
      Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)
      assert {:ok, %{orphans_deleted: 1, orphans_failed: 0}} = VoiceReports.purge()
      assert stored_objects(dir) == []
      assert count("voice_report_clip_tombstones") == 0

      assert {:ok, %{deleted: 0, failed: 0, orphans_deleted: 0, orphans_failed: 0}} =
               VoiceReports.purge()
    end

    test "closed mid-flight and the object delete fails: purge removes row, object and tombstone",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      Application.put_env(:world, :voice_report_clip_store, ClosedUndeletableStore)
      assert %{"error" => "report_closed"} = json_response(report(conn, signer, body), 409)

      assert count("voice_reports") == 1
      assert [_] = stored_objects(dir)

      assert %{rows: [["closed_mid_flight"]]} =
               Repo.query!("SELECT reason FROM voice_report_clip_tombstones")

      # Delete still down: the closed row and the tombstone both stay.
      assert {:ok, %{deleted: 0, failed: 1, orphans_deleted: 0, orphans_failed: 1}} =
               VoiceReports.purge()

      assert count("voice_reports") == 1
      assert count("voice_report_clip_tombstones") == 1

      Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)

      assert {:ok, %{deleted: 1, failed: 0, orphans_deleted: 1, orphans_failed: 0}} =
               VoiceReports.purge()

      assert count("voice_reports") == 0
      assert count("voice_report_clip_tombstones") == 0
      assert stored_objects(dir) == []
    end

    test "an orphan whose delete succeeds leaves no tombstone",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      Application.put_env(:world, :voice_report_clip_store, PurgingStore)
      assert json_response(report(conn, signer, body), 503)
      assert stored_objects(dir) == []
      assert count("voice_report_clip_tombstones") == 0
    end

    test "a tombstone bumped while the sweep deletes the object is not erased by that sweep",
         %{dir: dir} do
      key = ClipStore.key_for("22222222-2222-4222-8222-222222222222")
      :ok = ClipStore.Local.put(key, "orphan")
      assert [_] = stored_objects(dir)

      Repo.query!(
        "INSERT INTO voice_report_clip_tombstones (clip_key, reason, attempts, created_at) VALUES (?, 'row_gone', 1, '2026-01-01T00:00:00Z')",
        [key]
      )

      Application.put_env(:world, :voice_report_clip_store, RetombstoningStore)

      assert {:ok, %{orphans_deleted: 0, orphans_failed: 1}} = VoiceReports.purge()

      # The newer delete obligation (revision 2, not yet attempted) survives the sweep.
      assert %{rows: [[2, "closed_mid_flight", nil]]} =
               Repo.query!(
                 "SELECT revision, reason, last_attempt_at FROM voice_report_clip_tombstones"
               )

      # The "concurrent retry" re-created the object after the sweep deleted it.
      :ok = ClipStore.Local.put(key, "orphan again")
      assert [_] = stored_objects(dir)

      Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)
      assert {:ok, %{orphans_deleted: 1, orphans_failed: 0}} = VoiceReports.purge()
      assert count("voice_report_clip_tombstones") == 0
      assert stored_objects(dir) == []
    end

    test "a tombstone for an object that is already gone is completed idempotently",
         %{dir: dir} do
      Repo.query!(
        "INSERT INTO voice_report_clip_tombstones (clip_key, reason, attempts, created_at) VALUES (?, 'row_gone', 1, '2026-01-01T00:00:00Z')",
        [ClipStore.key_for("11111111-1111-4111-8111-111111111111")]
      )

      assert {:ok, %{orphans_deleted: 1, orphans_failed: 0}} = VoiceReports.purge()
      assert count("voice_report_clip_tombstones") == 0
      assert stored_objects(dir) == []
    end

    test "accepted report clears the pre-PUT put_pending tombstone",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      assert %{"report" => %{"status" => "accepted"}} =
               conn |> report(signer, body) |> json_response(201)

      assert count("voice_report_clip_tombstones") == 0
    end

    test "failed clip PUT clears the put_pending tombstone and leaves the pending row",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      Application.put_env(:world, :voice_report_clip_store, FailingStore)
      assert json_response(report(conn, signer, body), 503)

      assert count("voice_reports") == 1
      assert count("voice_report_clip_tombstones") == 0
    end

    test "sweep skips a put_pending tombstone while an open row still owns the clip",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])

      assert %{"report" => %{"report_id" => id}} =
               conn |> report(signer, body) |> json_response(201)

      key = ClipStore.key_for(id)

      Repo.query!(
        "INSERT INTO voice_report_clip_tombstones (clip_key, reason, attempts, created_at) VALUES (?, 'put_pending', 1, '2026-01-01T00:00:00Z')",
        [key]
      )

      assert [_] = stored_objects(dir)

      assert %{rows: [[nil]]} =
               Repo.query!(
                 "SELECT last_attempt_at FROM voice_report_clip_tombstones WHERE clip_key = ?",
                 [key]
               )

      assert {:ok, %{orphans_deleted: 0, orphans_failed: 0}} = VoiceReports.purge()
      assert count("voice_report_clip_tombstones") == 1
      assert [_] = stored_objects(dir)

      assert %{rows: [[attempted]]} =
               Repo.query!(
                 "SELECT last_attempt_at FROM voice_report_clip_tombstones WHERE clip_key = ?",
                 [key]
               )

      assert is_binary(attempted)
    end

    test "a retry never resurrects a closed case; a closed case cannot be fetched",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      q = %{request_id: "req-closed-01"}
      %{"report" => %{"report_id" => id}} = conn |> report(signer, body, q) |> json_response(201)

      Application.put_env(:world, :voice_report_clip_store, UndeletableStore)
      assert {:ok, :pending_delete} = VoiceReports.close(id, "mod-alice")
      assert count("voice_reports") == 1
      assert [_] = stored_objects(dir)

      # Closed (delete pending): not readable, not resurrected by a retry.
      assert {:error, :not_found} = VoiceReports.fetch_clip(id, "mod-bob")
      retry = build_conn() |> report(signer, body, q)
      assert %{"error" => "report_closed"} = json_response(retry, 409)
      assert %{rows: [["accepted"]]} = Repo.query!("SELECT status FROM voice_reports")
    end

    test "a case past retention is not readable before the sweep has run",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      %{"report" => %{"report_id" => id}} = conn |> report(signer, body) |> json_response(201)

      Repo.query!("UPDATE voice_reports SET created_at = '2000-01-01T00:00:00Z'")
      assert {:error, :not_found} = VoiceReports.fetch_clip(id, "mod-alice")
      assert count("voice_report_access_logs") == 0
    end
  end

  describe "operator controls" do
    test "fetch writes the access-audit row first; close deletes clip and row",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      %{"report" => %{"report_id" => id}} = conn |> report(signer, body) |> json_response(201)

      assert {:error, :invalid_operator} = VoiceReports.fetch_clip(id, "")
      assert count("voice_report_access_logs") == 0

      assert {:ok, ^body, _view} = VoiceReports.fetch_clip(id, "mod-alice")
      assert count("voice_report_access_logs") == 1

      %{rows: [[operator, action, report_id]]} =
        Repo.query!("SELECT operator, action, report_id FROM voice_report_access_logs")

      assert {operator, action, report_id} == {"mod-alice", "fetch", id}

      assert {:ok, :deleted} = VoiceReports.close(id, "mod-alice")
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
      assert count("voice_report_access_logs") == 2
      assert {:error, :not_found} = VoiceReports.fetch_clip(id, "mod-alice")
    end

    test "fetch fails closed when the access audit cannot be written",
         %{conn: conn, signer: signer, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      %{"report" => %{"report_id" => id}} = conn |> report(signer, body) |> json_response(201)

      Repo.query!("DROP TABLE voice_report_access_logs")
      assert {:error, :audit_failed} = VoiceReports.fetch_clip(id, "mod-alice")
    end

    test "a failed object delete keeps the row; the next sweep retries and finishes",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      %{"report" => %{"report_id" => id}} = conn |> report(signer, body) |> json_response(201)

      Application.put_env(:world, :voice_report_clip_store, UndeletableStore)
      assert {:ok, :pending_delete} = VoiceReports.close(id, "mod-alice")
      # Row (closed) and object both remain: nothing was silently dropped.
      assert count("voice_reports") == 1
      assert [_] = stored_objects(dir)
      assert {:ok, %{deleted: 0, failed: 1}} = VoiceReports.purge()

      Application.put_env(:world, :voice_report_clip_store, ClipStore.Local)
      assert {:ok, %{deleted: 1, failed: 0}} = VoiceReports.purge()
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
    end

    test "purge removes expired, closed and stale-pending cases with their objects",
         %{conn: conn, signer: signer, dir: dir, rkp: rkp, tkp: tkp} do
      seed_both!(rkp, tkp)
      {rctx, _tctx, rframes, _} = two_party_clip(rkp, tkp)
      body = Clip.encode_clip(@room, [Clip.stream(rctx, rframes)])
      conn |> report(signer, body) |> json_response(201)
      assert [_] = stored_objects(dir)

      # Fresh case survives.
      assert {:ok, %{deleted: 0, failed: 0}} = VoiceReports.purge()
      assert count("voice_reports") == 1

      # Past the 180-day default retention it (and its object) goes.
      future = DateTime.add(DateTime.utc_now(), 181 * 86_400, :second)
      assert {:ok, %{deleted: 1, failed: 0}} = VoiceReports.purge(future)
      assert count("voice_reports") == 0
      assert stored_objects(dir) == []
    end
  end
end
