defmodule World.Repo.Migrations.VoiceReports do
  @moduledoc """
  x0153: voice-report cases + operator access audit.

  `voice_reports` holds metadata only (quarantine object key, `clip_blake3`, counts, window,
  gap statistics, attribution snapshot) — **never** audio bytes. Timestamps are UTC ISO-8601 text
  with second precision (`...Z`), so string comparison is chronological (retention purge).
  """
  use Ecto.Migration

  def up do
    execute("""
    CREATE TABLE IF NOT EXISTS voice_reports (
      id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
      report_id TEXT NOT NULL,
      request_id TEXT NOT NULL,
      reporter_sub TEXT NOT NULL,
      target_sub TEXT NOT NULL,
      room_id TEXT NOT NULL,
      reason TEXT NOT NULL,
      status TEXT NOT NULL,
      request_fingerprint TEXT NOT NULL,
      clip_key TEXT,
      clip_blake3 TEXT,
      clip_bytes INTEGER,
      frame_count INTEGER,
      window_start_ms INTEGER,
      window_end_ms INTEGER,
      missing_frames INTEGER,
      dtx_silent_ticks INTEGER,
      checkpoints_total INTEGER,
      checkpoints_verified INTEGER,
      checkpoints_incomplete INTEGER,
      verified_frames INTEGER,
      integrity TEXT NOT NULL,
      attribution TEXT NOT NULL,
      created_at TEXT NOT NULL,
      closed_at TEXT
    );
    """)

    execute("""
    CREATE UNIQUE INDEX IF NOT EXISTS voice_reports_report_id_idx
      ON voice_reports (report_id);
    """)

    execute("""
    CREATE UNIQUE INDEX IF NOT EXISTS voice_reports_reporter_request_idx
      ON voice_reports (reporter_sub, request_id);
    """)

    execute("""
    CREATE INDEX IF NOT EXISTS voice_reports_created_at_idx
      ON voice_reports (created_at);
    """)

    execute("""
    CREATE TABLE IF NOT EXISTS voice_report_access_logs (
      id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
      report_id TEXT NOT NULL,
      operator TEXT NOT NULL,
      action TEXT NOT NULL,
      accessed_at TEXT NOT NULL
    );
    """)

    execute("""
    CREATE INDEX IF NOT EXISTS voice_report_access_logs_report_idx
      ON voice_report_access_logs (report_id, accessed_at);
    """)
  end

  def down do
    execute("DROP TABLE IF EXISTS voice_report_access_logs;")
    execute("DROP TABLE IF EXISTS voice_reports;")
  end
end
