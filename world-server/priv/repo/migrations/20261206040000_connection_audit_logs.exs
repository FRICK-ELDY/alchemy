defmodule World.Repo.Migrations.ConnectionAuditLogs do
  @moduledoc """
  x014c: connection-metadata audit log (Room Token issuance only; no voice / chat payload).

  Timestamps are UTC ISO-8601 text with second precision (`...Z`), so lexicographic order
  equals chronological order (window queries and the 90-day purge compare strings).
  """
  use Ecto.Migration

  def up do
    execute("""
    CREATE TABLE IF NOT EXISTS connection_audit_logs (
      id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
      user_id TEXT NOT NULL,
      room_id TEXT NOT NULL,
      room_jti TEXT NOT NULL,
      session_pub_spk TEXT NOT NULL,
      room_key_epoch INTEGER NOT NULL,
      client_ip TEXT NOT NULL,
      client_port INTEGER,
      content_rating TEXT NOT NULL,
      cert_fingerprint TEXT,
      allocated_at TEXT NOT NULL,
      expires_at TEXT NOT NULL
    );
    """)

    execute("""
    CREATE INDEX IF NOT EXISTS connection_audit_logs_user_room_idx
      ON connection_audit_logs (user_id, room_id, allocated_at);
    """)

    execute("""
    CREATE INDEX IF NOT EXISTS connection_audit_logs_allocated_at_idx
      ON connection_audit_logs (allocated_at);
    """)
  end

  def down do
    execute("DROP TABLE IF EXISTS connection_audit_logs;")
  end
end
