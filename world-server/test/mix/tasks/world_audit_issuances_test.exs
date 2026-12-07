defmodule Mix.Tasks.World.Audit.IssuancesTest do
  @moduledoc """
  x0154: `mix world.audit.issuances` prints attribution fields only, one JSON line per row.
  """
  use World.DataCase, async: false

  alias Mix.Tasks.World.Audit.Issuances
  alias World.Audit.ConnectionAuditLog

  @user "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @room "audit-task-room"
  @t0 ~U[2026-12-01 00:00:00Z]

  setup do
    shell = Mix.shell()
    Mix.shell(Mix.Shell.Process)
    on_exit(fn -> Mix.shell(shell) end)

    :ok =
      ConnectionAuditLog.record(%{
        user_id: @user,
        room_id: @room,
        room_jti: "jti-task-1",
        session_pub_spk: "spk-task",
        room_key_epoch: 3,
        client_ip: "203.0.113.7",
        client_port: 40_000,
        content_rating: "all_ages",
        cert_fingerprint: String.duplicate("cd", 32),
        allocated_at: @t0,
        expires_at: DateTime.add(@t0, 300, :second)
      })

    :ok
  end

  test "prints the matching row without network metadata" do
    Issuances.run(~w(--user #{@user} --room #{@room} --spk spk-task --epoch 3))

    assert_received {:mix_shell, :info, [line]}
    row = Jason.decode!(line)
    assert row["room_jti"] == "jti-task-1"
    assert row["session_pub_spk"] == "spk-task"
    assert row["room_key_epoch"] == 3
    refute Map.has_key?(row, "client_ip")
    refute Map.has_key?(row, "client_port")
    refute Map.has_key?(row, "cert_fingerprint")
    refute Map.has_key?(row, "content_rating")
    refute line =~ "203.0.113.7"
    refute line =~ "all_ages"
  end

  test "a storage error raises instead of printing an empty result" do
    Repo.query!("ALTER TABLE connection_audit_logs RENAME TO connection_audit_logs_off")

    try do
      assert_raise Mix.Error, ~r/audit lookup failed/, fn ->
        Issuances.run(~w(--user #{@user} --room #{@room} --spk spk-task --epoch 3))
      end

      refute_received {:mix_shell, :info, _}
    after
      Repo.query!("ALTER TABLE connection_audit_logs_off RENAME TO connection_audit_logs")
    end
  end

  test "a session key starting with '-' is matched when passed as --spk=value" do
    :ok =
      ConnectionAuditLog.record(%{
        user_id: @user,
        room_id: @room,
        room_jti: "jti-task-dash",
        session_pub_spk: "-dashkey_x",
        room_key_epoch: 3,
        client_ip: "203.0.113.8",
        client_port: 40_001,
        content_rating: "all_ages",
        cert_fingerprint: String.duplicate("ef", 32),
        allocated_at: @t0,
        expires_at: DateTime.add(@t0, 300, :second)
      })

    Issuances.run(["--user=#{@user}", "--room=#{@room}", "--spk=-dashkey_x", "--epoch=3"])

    assert_received {:mix_shell, :info, [line]}
    assert Jason.decode!(line)["room_jti"] == "jti-task-dash"
  end

  test "another epoch or key prints nothing" do
    Issuances.run(~w(--user #{@user} --room #{@room} --spk spk-task --epoch 4))
    Issuances.run(~w(--user #{@user} --room #{@room} --spk other --epoch 3))
    refute_received {:mix_shell, :info, _}
  end

  test "missing arguments raise the usage" do
    assert_raise Mix.Error, ~r/usage/, fn -> Issuances.run(~w(--user #{@user})) end
  end
end
