defmodule World.Moderation.VoiceReportIntake do
  @moduledoc """
  x0153: decodes the reply of the `voice-report-intake --serve` Port
  (`alchemy_protocol::voice_report_intake`; layout is documented there, big-endian).

  Guarantees: strict, total parsing — any truncation, trailing byte or bad marker is
  `{:error, :bad_reply}` (never a partial result); the parsed structure only carries what the
  Port computed (canonical signing bytes, signatures, audit codes, statistics).

  Non-guarantees: that any signature is valid or that a stream belongs to its claimed
  `sender_sub` — both are decided by `World.Moderation.VoiceReportVerifier`.
  """

  @magic "VR1"

  @type frame :: %{
          seq: non_neg_integer(),
          capture_tick: non_neg_integer(),
          timestamp_ms: non_neg_integer(),
          canon: binary(),
          sig: binary()
        }
  @type checkpoint :: %{
          start_seq: non_neg_integer(),
          end_seq: non_neg_integer(),
          frame_count: non_neg_integer(),
          audit: :verified | :digest_mismatch | :incomplete | :span_mismatch | :context_mismatch,
          canon: binary(),
          sig: binary()
        }
  @type stream :: %{
          sender_sub: String.t(),
          session_pub: binary(),
          epoch: non_neg_integer(),
          ts_min: non_neg_integer(),
          ts_max: non_neg_integer(),
          tick_min: non_neg_integer(),
          tick_max: non_neg_integer(),
          missing_frames: non_neg_integer(),
          dtx_silent_ticks: non_neg_integer(),
          frame_count: non_neg_integer(),
          verified_frames: non_neg_integer(),
          frames: [frame()],
          checkpoints: [checkpoint()]
        }
  @type t :: %{
          clip_blake3: String.t(),
          total_frames: non_neg_integer(),
          room_id: String.t(),
          streams: [stream()]
        }

  @doc "Parse a Port reply (`\"VR1\" …`)."
  @spec parse(binary()) :: {:ok, t()} | {:error, :bad_reply}
  def parse(
        <<@magic, blake3::binary-size(32), total::32, rl::16, room::binary-size(rl), n::16,
          rest::binary>>
      ) do
    with {:ok, streams} <- streams(rest, n, []) do
      {:ok,
       %{
         clip_blake3: Base.encode16(blake3, case: :lower),
         total_frames: total,
         room_id: room,
         streams: streams
       }}
    end
  end

  def parse(_), do: {:error, :bad_reply}

  defp streams(<<>>, 0, acc), do: {:ok, Enum.reverse(acc)}
  defp streams(_, 0, _acc), do: {:error, :bad_reply}

  defp streams(
         <<sl::16, sub::binary-size(sl), pub::binary-size(32), epoch::64, ts_min::64, ts_max::64,
           tick_min::64, tick_max::64, missing::64, silent::64, fc::32, vf::32, rest::binary>>,
         n,
         acc
       ) do
    with {:ok, frames, rest} <- frames(rest, fc, []),
         {:ok, ckpts, rest} <- checkpoints(rest) do
      stream = %{
        sender_sub: sub,
        session_pub: pub,
        epoch: epoch,
        ts_min: ts_min,
        ts_max: ts_max,
        tick_min: tick_min,
        tick_max: tick_max,
        missing_frames: missing,
        dtx_silent_ticks: silent,
        frame_count: fc,
        verified_frames: vf,
        frames: frames,
        checkpoints: ckpts
      }

      streams(rest, n - 1, [stream | acc])
    end
  end

  defp streams(_, _, _), do: {:error, :bad_reply}

  defp frames(rest, 0, acc), do: {:ok, Enum.reverse(acc), rest}

  defp frames(
         <<seq::64, tick::64, ts::64, cl::16, canon::binary-size(cl), sig::binary-size(64),
           rest::binary>>,
         n,
         acc
       ) do
    frame = %{seq: seq, capture_tick: tick, timestamp_ms: ts, canon: canon, sig: sig}
    frames(rest, n - 1, [frame | acc])
  end

  defp frames(_, _, _), do: {:error, :bad_reply}

  defp checkpoints(<<count::16, rest::binary>>), do: checkpoints(rest, count, [])
  defp checkpoints(_), do: {:error, :bad_reply}

  defp checkpoints(rest, 0, acc), do: {:ok, Enum.reverse(acc), rest}

  defp checkpoints(
         <<start::64, stop::64, count::32, audit::8, cl::16, canon::binary-size(cl),
           sig::binary-size(64), rest::binary>>,
         n,
         acc
       ) do
    with {:ok, audit} <- audit(audit) do
      ckpt = %{
        start_seq: start,
        end_seq: stop,
        frame_count: count,
        audit: audit,
        canon: canon,
        sig: sig
      }

      checkpoints(rest, n - 1, [ckpt | acc])
    end
  end

  defp checkpoints(_, _, _), do: {:error, :bad_reply}

  defp audit(0), do: {:ok, :verified}
  defp audit(1), do: {:ok, :digest_mismatch}
  defp audit(2), do: {:ok, :incomplete}
  defp audit(3), do: {:ok, :span_mismatch}
  defp audit(4), do: {:ok, :context_mismatch}
  defp audit(_), do: {:error, :bad_reply}
end
