defmodule World.Audit.ConnectionAuditLogTest do
  @moduledoc """
  x014c: `ConnectionAuditLog` persistence, window / key queries, attribution-only
  projection, and the 90-day purge (direct calls; the purger ticker is off in ExUnit).
  """
  use World.DataCase, async: false

  alias World.Audit.ConnectionAuditLog, as: Log
  alias World.Audit.ConnectionLogPurger

  @user "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @room "audit-room"
  @t0 ~U[2026-12-01 00:00:00Z]

  defp attrs(overrides \\ %{}) do
    Map.merge(
      %{
        user_id: @user,
        room_id: @room,
        room_jti: "jti-#{System.unique_integer([:positive])}",
        session_pub_spk: "spk-a",
        room_key_epoch: 1,
        client_ip: "203.0.113.9",
        client_port: 50_000,
        content_rating: "all_ages",
        cert_fingerprint: nil,
        allocated_at: @t0,
        expires_at: DateTime.add(@t0, 300, :second)
      },
      overrides
    )
  end

  defp count do
    %{rows: [[n]]} = Repo.query!("SELECT COUNT(*) FROM connection_audit_logs")
    n
  end

  describe "record/1" do
    test "persists the full metadata row" do
      assert :ok = Log.record(attrs(%{cert_fingerprint: String.duplicate("ab", 32)}))

      assert {:ok, [row]} =
               Log.list_with_network_meta(@user, @room, @t0, DateTime.add(@t0, 60, :second))

      assert row.user_id == @user
      assert row.room_id == @room
      assert row.session_pub_spk == "spk-a"
      assert row.room_key_epoch == 1
      assert row.client_ip == "203.0.113.9"
      assert row.client_port == 50_000
      assert row.content_rating == "all_ages"
      assert row.cert_fingerprint == String.duplicate("ab", 32)
      assert row.allocated_at == @t0
      assert row.expires_at == DateTime.add(@t0, 300, :second)
    end

    test "port and fingerprint are optional" do
      assert :ok = Log.record(attrs(%{client_port: nil, cert_fingerprint: nil}))

      assert {:ok, [row]} =
               Log.list_with_network_meta(@user, @room, @t0, DateTime.add(@t0, 60, :second))

      assert row.client_port == nil
      assert row.cert_fingerprint == nil
    end

    test "table has no column for payload, room key, JWT or private key" do
      %{rows: rows} = Repo.query!("PRAGMA table_info(connection_audit_logs)")
      columns = Enum.map(rows, fn [_cid, name | _] -> name end)

      assert Enum.sort(columns) ==
               Enum.sort(~w(id user_id room_id room_jti session_pub_spk room_key_epoch
                            client_ip client_port content_rating cert_fingerprint
                            allocated_at expires_at))
    end

    test "unknown keys (room_key / raw JWT) are dropped, never stored" do
      assert :ok =
               Log.record(
                 attrs(%{room_key: "SECRET-ROOM-KEY", token: "RAW.JWT.VALUE", csr_pem: "CSR"})
               )

      %{rows: rows} = Repo.query!("SELECT * FROM connection_audit_logs")
      flat = rows |> List.flatten() |> Enum.map_join(" ", &to_string/1)
      refute flat =~ "SECRET-ROOM-KEY"
      refute flat =~ "RAW.JWT.VALUE"
      refute flat =~ "CSR"
    end

    test "invalid attributes are rejected and nothing is stored" do
      assert {:error, :audit_log_failed} = Log.record(attrs(%{user_id: ""}))
      assert {:error, :audit_log_failed} = Log.record(attrs(%{room_key_epoch: -1}))
      assert {:error, :audit_log_failed} = Log.record(attrs(%{client_port: 70_000}))
      assert {:error, :audit_log_failed} = Log.record(attrs(%{client_ip: nil}))
      assert {:error, :audit_log_failed} = Log.record(attrs(%{allocated_at: "2026-12-01"}))
      assert count() == 0
    end

    test "storage failure returns :audit_log_failed" do
      Repo.query!("DROP TABLE connection_audit_logs")
      assert {:error, :audit_log_failed} = Log.record(attrs())
    end
  end

  describe "window / key queries" do
    test "a time window returns every overlapping row for (user, room), including different spk" do
      assert :ok = Log.record(attrs(%{room_jti: "j1", session_pub_spk: "spk-a"}))

      assert :ok =
               Log.record(
                 attrs(%{
                   room_jti: "j2",
                   session_pub_spk: "spk-b",
                   room_key_epoch: 2,
                   allocated_at: DateTime.add(@t0, 120, :second),
                   expires_at: DateTime.add(@t0, 420, :second)
                 })
               )

      # other user / other room / outside the window must not appear
      assert :ok = Log.record(attrs(%{room_jti: "other-user", user_id: "someone-else"}))
      assert :ok = Log.record(attrs(%{room_jti: "other-room", room_id: "other-room"}))

      assert :ok =
               Log.record(
                 attrs(%{
                   room_jti: "later",
                   allocated_at: DateTime.add(@t0, 3600, :second),
                   expires_at: DateTime.add(@t0, 3900, :second)
                 })
               )

      assert {:ok, rows} =
               Log.list_issuances(
                 @user,
                 @room,
                 DateTime.add(@t0, 100, :second),
                 DateTime.add(@t0, 200, :second)
               )

      assert Enum.map(rows, & &1.room_jti) == ["j1", "j2"]
      assert Enum.map(rows, & &1.session_pub_spk) == ["spk-a", "spk-b"]
    end

    test "window edges are inclusive and non-overlapping windows return nothing" do
      assert :ok = Log.record(attrs(%{room_jti: "edge"}))
      exp = DateTime.add(@t0, 300, :second)

      assert {:ok, [_]} = Log.list_issuances(@user, @room, exp, DateTime.add(exp, 10, :second))

      assert {:ok, []} =
               Log.list_issuances(
                 @user,
                 @room,
                 DateTime.add(exp, 1, :second),
                 DateTime.add(exp, 10, :second)
               )

      assert {:ok, []} =
               Log.list_issuances(
                 @user,
                 @room,
                 DateTime.add(@t0, -100, :second),
                 DateTime.add(@t0, -1, :second)
               )
    end

    test "sub-second window bounds: from rounds up, to rounds down" do
      assert :ok = Log.record(attrs(%{room_jti: "sub"}))
      exp = DateTime.add(@t0, 300, :second)
      half = fn dt -> %{dt | microsecond: {500_000, 6}} end

      # Window starts 0.5s after the row expired: no real overlap.
      assert {:ok, []} =
               Log.list_issuances(@user, @room, half.(exp), DateTime.add(exp, 10, :second))

      # Window ends 0.5s before the row was allocated: no real overlap.
      assert {:ok, []} =
               Log.list_issuances(
                 @user,
                 @room,
                 DateTime.add(@t0, -10, :second),
                 half.(DateTime.add(@t0, -1, :second))
               )

      # Fractional bounds that do overlap still match.
      assert {:ok, [_]} =
               Log.list_issuances(@user, @room, half.(DateTime.add(exp, -1, :second)), exp)
    end

    test "a window ending exactly at allocated_at includes the row; an inverted window is empty" do
      assert :ok = Log.record(attrs(%{room_jti: "at-start"}))

      assert {:ok, [_]} =
               Log.list_issuances(@user, @room, DateTime.add(@t0, -60, :second), @t0)

      assert {:ok, []} =
               Log.list_issuances(
                 @user,
                 @room,
                 DateTime.add(@t0, 200, :second),
                 DateTime.add(@t0, 100, :second)
               )

      assert {:ok, []} =
               Log.list_with_network_meta(
                 @user,
                 @room,
                 DateTime.add(@t0, 200, :second),
                 DateTime.add(@t0, 100, :second)
               )
    end

    test "query results are attribution-only (no IP / port / fingerprint / rating)" do
      assert :ok = Log.record(attrs(%{cert_fingerprint: String.duplicate("cd", 32)}))

      assert {:ok, [row]} =
               Log.list_issuances(@user, @room, @t0, DateTime.add(@t0, 60, :second))

      assert Enum.sort(Map.keys(row)) ==
               Enum.sort(
                 ~w(user_id room_id room_jti session_pub_spk room_key_epoch allocated_at expires_at)a
               )
    end

    test "key lookup matches (user, room, spk, epoch) exactly" do
      assert :ok =
               Log.record(attrs(%{room_jti: "k1", session_pub_spk: "spk-a", room_key_epoch: 1}))

      assert :ok =
               Log.record(attrs(%{room_jti: "k2", session_pub_spk: "spk-a", room_key_epoch: 1}))

      assert :ok =
               Log.record(attrs(%{room_jti: "k3", session_pub_spk: "spk-a", room_key_epoch: 2}))

      assert :ok =
               Log.record(attrs(%{room_jti: "k4", session_pub_spk: "spk-b", room_key_epoch: 1}))

      assert {:ok, rows} = Log.list_issuances_for_key(@user, @room, "spk-a", 1)
      assert Enum.map(rows, & &1.room_jti) == ["k1", "k2"]
      assert {:ok, []} = Log.list_issuances_for_key(@user, @room, "spk-z", 1)
    end

    test "report_snapshot drops network metadata even from a full row" do
      assert :ok = Log.record(attrs(%{cert_fingerprint: String.duplicate("ef", 32)}))

      assert {:ok, [full]} =
               Log.list_with_network_meta(@user, @room, @t0, DateTime.add(@t0, 60, :second))

      snapshot = Log.report_snapshot(full)

      assert Enum.sort(Map.keys(snapshot)) ==
               Enum.sort(
                 ~w(user_id room_id room_jti session_pub_spk room_key_epoch allocated_at expires_at)a
               )

      refute Map.has_key?(snapshot, :client_ip)
      refute Map.has_key?(snapshot, :client_port)
      refute Map.has_key?(snapshot, :cert_fingerprint)
    end
  end

  describe "purge_older_than/2" do
    test "deletes rows older than 90 days and keeps newer ones (cutoff row kept)" do
      now = ~U[2026-12-06 00:00:00Z]
      cutoff = DateTime.add(now, -90 * 86_400, :second)

      assert :ok =
               Log.record(
                 attrs(%{
                   room_jti: "old",
                   allocated_at: DateTime.add(cutoff, -1, :second),
                   expires_at: cutoff
                 })
               )

      assert :ok =
               Log.record(
                 attrs(%{
                   room_jti: "at-cutoff",
                   allocated_at: cutoff,
                   expires_at: DateTime.add(cutoff, 300, :second)
                 })
               )

      assert :ok =
               Log.record(
                 attrs(%{
                   room_jti: "recent",
                   allocated_at: DateTime.add(now, -86_400, :second),
                   expires_at: now
                 })
               )

      assert {:ok, 1} = Log.purge_older_than(now, 90)

      assert {:ok, rows} =
               Log.list_with_network_meta(
                 @user,
                 @room,
                 DateTime.add(now, -200 * 86_400, :second),
                 now
               )

      assert Enum.map(rows, & &1.room_jti) == ["at-cutoff", "recent"]
    end

    test "a backlog larger than one batch is fully purged" do
      now = ~U[2026-12-06 00:00:00Z]
      old = DateTime.add(now, -100 * 86_400, :second)

      for i <- 1..1_005 do
        assert :ok =
                 Log.record(attrs(%{room_jti: "bulk-#{i}", allocated_at: old, expires_at: old}))
      end

      assert :ok = Log.record(attrs(%{room_jti: "keep", allocated_at: now, expires_at: now}))

      assert {:ok, 1_005} = Log.purge_older_than(now, 90)
      assert count() == 1
    end

    test "default retention is 90 days and an invalid config falls back to it" do
      assert Log.default_retention_days() == 90
      assert Log.retention_days() == 90

      previous = Application.get_env(:world, :connection_audit_retention_days)
      on_exit(fn -> Application.put_env(:world, :connection_audit_retention_days, previous) end)

      for bad <- [0, -5, "90", nil] do
        Application.put_env(:world, :connection_audit_retention_days, bad)
        assert Log.retention_days() == 90
      end
    end

    test "the purger process deletes expired rows on :tick" do
      previous = Application.get_env(:world, :connection_audit_purge_ms)
      # Side effect: the purger re-arms a 1h timer on this tick. It re-reads the config when it
      # fires, so after `on_exit` restores 0 that stray timer is a no-op.
      Application.put_env(:world, :connection_audit_purge_ms, 3_600_000)

      on_exit(fn -> Application.put_env(:world, :connection_audit_purge_ms, previous) end)

      old = DateTime.add(DateTime.utc_now(), -91 * 86_400, :second)
      assert :ok = Log.record(attrs(%{room_jti: "old", allocated_at: old, expires_at: old}))

      assert :ok =
               Log.record(
                 attrs(%{
                   room_jti: "fresh",
                   allocated_at: DateTime.utc_now(),
                   expires_at: DateTime.utc_now()
                 })
               )

      pid = Process.whereis(ConnectionLogPurger)
      assert is_pid(pid)
      send(pid, :tick)
      # Synchronous call: processed after the :tick above (mailbox order).
      _ = :sys.get_state(pid)

      assert count() == 1
      assert %{rows: [["fresh"]]} = Repo.query!("SELECT room_jti FROM connection_audit_logs")
    end

    test "the purger does nothing while disabled (purge_ms 0)" do
      old = DateTime.add(DateTime.utc_now(), -91 * 86_400, :second)
      assert :ok = Log.record(attrs(%{room_jti: "old", allocated_at: old, expires_at: old}))

      pid = Process.whereis(ConnectionLogPurger)
      send(pid, :tick)
      _ = :sys.get_state(pid)

      assert count() == 1
    end
  end
end
