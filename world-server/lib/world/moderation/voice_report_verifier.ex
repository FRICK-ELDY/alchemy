defmodule World.Moderation.VoiceReportVerifier do
  @moduledoc """
  x0153: attribution + signature verification of a voice report against the issuance ledger
  (`World.Audit.ConnectionAuditLog`, x014c). Host-untrusted: only world's own records and the
  sender's Ed25519 signatures are consulted.

  Guarantees (all must hold or the report is refused and nothing is stored):

  - Reporter and target both held a Room Token for the room under the **same** `room_key_epoch`
    with overlapping validity (`check_shared_issuance/3`).
  - Every stream's `sender_sub` is the reporter or the target, and `(sender_sub, session_pub,
    epoch)` equals an issuance row for exactly that room (a row of another epoch is never used).
  - Every frame's declared `timestamp_ms` lies inside the validity of a matching row, widened
    by `:voice_report_clock_skew_seconds` (default ±120 s).
  - Every frame and checkpoint signature verifies (`:crypto` Ed25519) over the canonical bytes the
    Port derived, under the session key the ledger recorded.
  - Clip size is bounded **before** any signature work: streams, total frames, per-stream
    `capture_tick` width (≤ 60 s) and declared wall-clock width.
  - Signature work runs under `World.Moderation.VerifySlots` (bounded concurrency).
  - A checkpoint whose frames are all present but whose digest differs is a refusal
    (`:checkpoint_digest_mismatch`); missing frames / no checkpoint are accepted but reported as
    **not** integrity-verified (`:partial` / `:unverifiable`), never `:verified`.

  Non-guarantees: real presence, hearing or speaking; true wall-clock time of speech (the
  timestamp is a sender claim bounded by the issuance window); ordering across devices; why
  frames are missing; which frames were omitted outside the clip.
  """

  alias World.Audit.ConnectionAuditLog
  alias World.Moderation.{IssuanceWindows, VerifySlots, VoiceReportConfig}

  @type snapshot :: ConnectionAuditLog.attribution()

  @type stream_summary :: %{
          sender_sub: String.t(),
          session_pub: String.t(),
          epoch: non_neg_integer(),
          frame_count: non_neg_integer(),
          verified_frames: non_neg_integer(),
          integrity: :verified | :partial | :unverifiable
        }

  @type summary :: %{
          frame_count: non_neg_integer(),
          window_start_ms: non_neg_integer(),
          window_end_ms: non_neg_integer(),
          missing_frames: non_neg_integer(),
          dtx_silent_ticks: non_neg_integer(),
          checkpoints_total: non_neg_integer(),
          checkpoints_verified: non_neg_integer(),
          checkpoints_incomplete: non_neg_integer(),
          verified_frames: non_neg_integer(),
          integrity: :verified | :partial | :unverifiable,
          streams: [stream_summary()],
          attribution: [snapshot()]
        }

  @typedoc "Time during which reporter and target both held a Token for one `room_key_epoch`."
  @type shared_window :: %{
          epoch: non_neg_integer(),
          from_ms: integer(),
          to_ms: integer()
        }

  @type shared :: %{snapshots: [snapshot()], windows: [shared_window()]}

  @doc """
  Reporter and target share a room issuance: some rows with the same `room_key_epoch` whose
  `[allocated_at, expires_at]` overlap. Returns attribution snapshots of the **most recent**
  overlapping pair (IP / port / fingerprint are never included) and every overlap as a
  `shared_window` — an attached clip is later bound to those windows (`verify_clip/2`), so a
  past co-presence in one epoch never vouches for audio of another epoch or time.

  Cost is `O(n log n)` in the number of ledger rows (see `World.Moderation.IssuanceWindows`);
  there is no pairwise row comparison.
  """
  @spec check_shared_issuance(String.t(), String.t(), String.t()) ::
          {:ok, shared()} | {:error, :no_shared_issuance | :storage_error}
  def check_shared_issuance(room_id, reporter, target) do
    from = DateTime.from_unix!(0)
    to = DateTime.add(DateTime.utc_now(), 86_400, :second)

    with {:ok, mine} <- ConnectionAuditLog.list_issuances(reporter, room_id, from, to),
         {:ok, theirs} <- ConnectionAuditLog.list_issuances(target, room_id, from, to) do
      case shared_windows(mine, theirs) do
        [] ->
          {:error, :no_shared_issuance}

        windows ->
          latest = List.last(windows)

          {:ok,
           %{
             snapshots:
               Enum.map(
                 [overlapping_row(mine, latest), overlapping_row(theirs, latest)],
                 &ConnectionAuditLog.report_snapshot/1
               ),
             windows: windows
           }}
      end
    end
  end

  defp shared_windows(mine, theirs) do
    theirs_by_epoch = Enum.group_by(theirs, & &1.room_key_epoch, &row_window/1)

    mine
    |> Enum.group_by(& &1.room_key_epoch, &row_window/1)
    |> Enum.flat_map(fn {epoch, mine_windows} ->
      epoch_overlaps(epoch, mine_windows, Map.get(theirs_by_epoch, epoch, []))
    end)
    |> Enum.sort_by(&{&1.from_ms, &1.epoch})
  end

  defp epoch_overlaps(_epoch, _mine, []), do: []

  defp epoch_overlaps(epoch, mine, theirs) do
    IssuanceWindows.merge(mine)
    |> IssuanceWindows.intersect(IssuanceWindows.merge(theirs))
    |> Enum.map(fn {from, to} -> %{epoch: epoch, from_ms: from, to_ms: to} end)
  end

  # A ledger row that overlaps `window` (one always exists: the window came from such rows).
  defp overlapping_row(rows, %{epoch: epoch, from_ms: from, to_ms: to}) do
    Enum.find(rows, fn r ->
      {row_from, row_to} = row_window(r)
      r.room_key_epoch == epoch and row_from <= to and row_to >= from
    end)
  end

  defp row_window(r), do: {unix_ms(r.allocated_at), unix_ms(r.expires_at)}
  defp unix_ms(%DateTime{} = dt), do: DateTime.to_unix(dt, :millisecond)

  @doc """
  Verify a parsed Port reply (`World.Moderation.VoiceReportIntake.parse/1`) for `room_id`
  reported by `reporter` against `target`. `shared` is the result of `check_shared_issuance/3`:
  every stream's epoch must be one the two shared, and every frame timestamp must lie inside
  such an overlap (± clock skew).
  """
  @spec verify_clip(map(), %{
          room_id: String.t(),
          reporter: String.t(),
          target: String.t(),
          shared: shared()
        }) :: {:ok, summary()} | {:error, atom()}
  def verify_clip(parsed, %{room_id: room_id, reporter: reporter, target: target, shared: shared}) do
    with :ok <- check_room(parsed, room_id),
         :ok <- check_limits(parsed),
         :ok <- check_senders(parsed.streams, reporter, target),
         {:ok, snapshots} <- attribute(parsed.streams, room_id),
         :ok <- check_shared_windows(parsed.streams, shared.windows),
         :ok <- verify_signatures(parsed.streams),
         :ok <- check_audits(parsed.streams) do
      {:ok, summarize(parsed, snapshots)}
    end
  end

  # Both parties must have held a Token **at the same time, in the same epoch** as the audio.
  defp check_shared_windows(streams, windows) do
    Enum.reduce_while(streams, :ok, fn s, :ok ->
      case check_stream_window(s, windows) do
        :ok -> {:cont, :ok}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp check_stream_window(s, windows) do
    case for(w <- windows, w.epoch == s.epoch, do: {w.from_ms, w.to_ms}) do
      [] ->
        {:error, :no_shared_issuance}

      own ->
        if IssuanceWindows.covered?(timestamps(s), own, skew_ms()),
          do: :ok,
          else: {:error, :timestamp_outside_issuance}
    end
  end

  defp timestamps(%{frames: frames}), do: Enum.map(frames, & &1.timestamp_ms)
  defp skew_ms, do: VoiceReportConfig.clock_skew_seconds() * 1_000
  defp check_room(%{room_id: room_id}, room_id), do: :ok
  defp check_room(_, _), do: {:error, :clip_room_mismatch}

  defp check_limits(%{streams: streams, total_frames: total}) do
    cond do
      length(streams) > VoiceReportConfig.max_streams() ->
        {:error, :clip_limits_exceeded}

      total > VoiceReportConfig.max_total_frames() ->
        {:error, :clip_limits_exceeded}

      Enum.any?(streams, &stream_too_long?/1) ->
        {:error, :clip_too_long}

      overall_width(streams) > VoiceReportConfig.max_clip_width_ms() + 2 * skew_ms() ->
        {:error, :clip_too_long}

      true ->
        :ok
    end
  end

  defp stream_too_long?(s) do
    s.tick_max - s.tick_min + 1 > VoiceReportConfig.max_clip_ticks() or
      s.ts_max - s.ts_min > VoiceReportConfig.max_clip_width_ms()
  end

  # Two devices may each be off by up to the skew allowance in opposite directions, so streams of one
  # real moment can be up to 2 * skew apart (each stream alone is still bound by the width limit).
  defp overall_width(streams) do
    Enum.max(Enum.map(streams, & &1.ts_max)) - Enum.min(Enum.map(streams, & &1.ts_min))
  end

  defp check_senders(streams, reporter, target) do
    if Enum.all?(streams, &(&1.sender_sub in [reporter, target])),
      do: :ok,
      else: {:error, :foreign_sender}
  end

  # Each stream must match ledger rows for its exact (sender, room, session_pub, epoch), and every
  # frame's declared time must fall inside one of those rows' (skew-widened) validity windows.
  defp attribute(streams, room_id) do
    Enum.reduce_while(streams, {:ok, []}, fn s, {:ok, acc} ->
      case attribute_stream(s, room_id) do
        {:ok, snapshots} -> {:cont, {:ok, acc ++ snapshots}}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp attribute_stream(s, room_id) do
    spk = Base.url_encode64(s.session_pub, padding: false)

    case ConnectionAuditLog.list_issuances_for_key(s.sender_sub, room_id, spk, s.epoch) do
      {:ok, []} ->
        {:error, :attribution_mismatch}

      {:ok, rows} ->
        if IssuanceWindows.covered?(timestamps(s), Enum.map(rows, &row_window/1), skew_ms()),
          do: {:ok, relevant_snapshots(rows, s)},
          else: {:error, :timestamp_outside_issuance}

      {:error, _} ->
        {:error, :storage_error}
    end
  end

  # Only rows that overlap the stream's declared time range are copied into the case (a long-lived
  # key can have thousands of renewal rows; the case needs the ones that vouch for this audio).
  defp relevant_snapshots(rows, %{ts_min: ts_min, ts_max: ts_max}) do
    skew = skew_ms()

    rows
    |> Enum.filter(fn r ->
      {from, to} = row_window(r)
      from - skew <= ts_max and to + skew >= ts_min
    end)
    |> Enum.map(&ConnectionAuditLog.report_snapshot/1)
  end

  defp verify_signatures(streams) do
    VerifySlots.with_slot(fn ->
      if Enum.all?(streams, &stream_signatures_ok?/1),
        do: :ok,
        else: {:error, :invalid_signature}
    end)
  end

  defp stream_signatures_ok?(%{session_pub: pub, frames: frames, checkpoints: ckpts}) do
    Enum.all?(frames, &signature_ok?(&1.canon, &1.sig, pub)) and
      Enum.all?(ckpts, &signature_ok?(&1.canon, &1.sig, pub))
  end

  defp signature_ok?(canon, sig, pub) do
    :crypto.verify(:eddsa, :none, canon, sig, [pub, :ed25519])
  rescue
    _ -> false
  end

  defp check_audits(streams) do
    audits = for s <- streams, c <- s.checkpoints, do: c.audit

    cond do
      :digest_mismatch in audits ->
        {:error, :checkpoint_digest_mismatch}

      Enum.any?(audits, &(&1 in [:span_mismatch, :context_mismatch])) ->
        {:error, :checkpoint_inconsistent}

      true ->
        :ok
    end
  end

  defp summarize(parsed, snapshots) do
    streams = parsed.streams
    ckpts = Enum.flat_map(streams, & &1.checkpoints)
    verified_frames = streams |> Enum.map(& &1.verified_frames) |> Enum.sum()
    missing = streams |> Enum.map(& &1.missing_frames) |> Enum.sum()
    incomplete = incomplete_count(ckpts)

    stream_summaries =
      Enum.map(streams, fn s ->
        %{
          sender_sub: s.sender_sub,
          session_pub: Base.url_encode64(s.session_pub, padding: false),
          epoch: s.epoch,
          frame_count: s.frame_count,
          verified_frames: s.verified_frames,
          integrity:
            integrity(
              s.verified_frames,
              s.frame_count,
              s.missing_frames,
              incomplete_count(s.checkpoints)
            )
        }
      end)

    %{
      frame_count: parsed.total_frames,
      window_start_ms: streams |> Enum.map(& &1.ts_min) |> Enum.min(),
      window_end_ms: streams |> Enum.map(& &1.ts_max) |> Enum.max(),
      missing_frames: missing,
      dtx_silent_ticks: streams |> Enum.map(& &1.dtx_silent_ticks) |> Enum.sum(),
      checkpoints_total: length(ckpts),
      checkpoints_verified: Enum.count(ckpts, &(&1.audit == :verified)),
      checkpoints_incomplete: incomplete,
      verified_frames: verified_frames,
      integrity: integrity(verified_frames, parsed.total_frames, missing, incomplete),
      streams: stream_summaries,
      attribution: dedupe(snapshots)
    }
  end

  defp incomplete_count(checkpoints), do: Enum.count(checkpoints, &(&1.audit == :incomplete))

  # `:verified` only when every frame is covered by a fully present, digest-matching checkpoint
  # AND nothing is missing: no `seq` gap between submitted frames (also across checkpoint
  # boundaries) and no checkpoint whose frames are absent from the clip.
  defp integrity(verified, total, 0, 0) when total > 0 and verified == total, do: :verified
  defp integrity(verified, _total, _missing, _incomplete) when verified > 0, do: :partial
  defp integrity(_verified, _total, _missing, _incomplete), do: :unverifiable

  defp dedupe(snapshots), do: Enum.uniq_by(snapshots, & &1.room_jti)
end
