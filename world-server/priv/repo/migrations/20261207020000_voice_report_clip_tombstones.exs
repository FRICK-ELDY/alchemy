defmodule World.Repo.Migrations.VoiceReportClipTombstones do
  @moduledoc """
  x0153 / P0-2: durable "delete pending" markers for quarantined clip objects.

  A tombstone is keyed by the **object key** (not by the case row) so it outlives the
  `voice_reports` row. It holds no audio, no reporter / target identity, and no case content:
  only the object key, a coarse reason, an attempt counter, a `revision` and timestamps (UTC
  ISO-8601 text, second precision, same shape as `voice_reports`).

  `revision` is bumped every time the same key is tombstoned again (a concurrent identical retry
  can re-create the object after a sweep deleted it). The sweep removes a tombstone only if the
  revision it read is still current, so a fresh delete obligation is never erased.
  """
  use Ecto.Migration

  def up do
    execute("""
    CREATE TABLE IF NOT EXISTS voice_report_clip_tombstones (
      id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
      clip_key TEXT NOT NULL,
      reason TEXT NOT NULL,
      attempts INTEGER NOT NULL DEFAULT 0,
      revision INTEGER NOT NULL DEFAULT 1,
      created_at TEXT NOT NULL,
      last_attempt_at TEXT
    );
    """)

    execute("""
    CREATE UNIQUE INDEX IF NOT EXISTS voice_report_clip_tombstones_key_idx
      ON voice_report_clip_tombstones (clip_key);
    """)
  end

  def down do
    execute("DROP TABLE IF EXISTS voice_report_clip_tombstones;")
  end
end
