defmodule World.Moderation.VoiceReportConfig do
  @moduledoc """
  x0153: configured ceilings for the voice-report intake (`config :world, …`), each with a safe
  default and a hard clamp so a bad value cannot widen a bound past the protocol ceiling.

  | key | default | meaning |
  |:---|---:|:---|
  | `:voice_report_max_body_bytes` | 4 MiB | HTTP body bytes actually received (≤ 8 MiB protocol ceiling) |
  | `:voice_report_read_timeout_ms` | 10 000 | total body read deadline |
  | `:voice_report_max_streams` | 8 | `(sender, session_pub, epoch)` streams per clip |
  | `:voice_report_max_total_frames` | 12 000 | frames per clip over all streams |
  | `:voice_report_max_clip_ticks` | 3 000 | per-stream signed `capture_tick` width (60 s @ 20 ms) |
  | `:voice_report_ts_tolerance_ms` | 1 000 | slack on the declared 60 s wall-clock width |
  | `:voice_report_clock_skew_seconds` | 120 | `timestamp_ms` vs issuance validity slack (±) |
  | `:voice_report_verify_concurrency` | 2 | simultaneous Ed25519 verification passes |
  | `:voice_report_port_timeout_ms` | 15 000 | one intake Port parse |
  | `:voice_report_retention_days` | 180 | clip + metadata retention |

  Guarantees: every getter returns a positive integer within its clamp.
  Non-guarantees: that operators choose sensible values.
  """

  # `alchemy_protocol::decode_limits::MAX_VOICE_REPORT_BYTES`
  @protocol_max_body_bytes 8 * 1024 * 1024

  @spec max_body_bytes() :: pos_integer()
  def max_body_bytes,
    do: clamp(:voice_report_max_body_bytes, 4 * 1024 * 1024, @protocol_max_body_bytes)

  @spec read_timeout_ms() :: pos_integer()
  def read_timeout_ms, do: clamp(:voice_report_read_timeout_ms, 10_000, 120_000)

  @spec max_streams() :: pos_integer()
  def max_streams, do: clamp(:voice_report_max_streams, 8, 64)

  @spec max_total_frames() :: pos_integer()
  def max_total_frames, do: clamp(:voice_report_max_total_frames, 12_000, 64 * 3_100)

  @spec max_clip_ticks() :: pos_integer()
  def max_clip_ticks, do: clamp(:voice_report_max_clip_ticks, 3_000, 3_000)

  @spec ts_tolerance_ms() :: pos_integer()
  def ts_tolerance_ms, do: clamp(:voice_report_ts_tolerance_ms, 1_000, 10_000)

  @spec clock_skew_seconds() :: pos_integer()
  def clock_skew_seconds, do: clamp(:voice_report_clock_skew_seconds, 120, 3_600)

  @spec verify_concurrency() :: pos_integer()
  def verify_concurrency, do: clamp(:voice_report_verify_concurrency, 2, 64)

  @spec port_timeout_ms() :: pos_integer()
  def port_timeout_ms, do: clamp(:voice_report_port_timeout_ms, 15_000, 120_000)

  @spec retention_days() :: pos_integer()
  def retention_days, do: clamp(:voice_report_retention_days, 180, 3_650)

  @doc "Declared wall-clock width allowed for one clip (60 s + tolerance), in ms."
  @spec max_clip_width_ms() :: pos_integer()
  def max_clip_width_ms, do: max_clip_ticks() * 20 + ts_tolerance_ms()

  defp clamp(key, default, max) do
    case Application.get_env(:world, key, default) do
      n when is_integer(n) and n > 0 -> min(n, max)
      _ -> default
    end
  end
end
