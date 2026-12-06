defmodule WorldWeb.VoiceReportController do
  @moduledoc """
  x0153: `POST /api/v1/moderation/voice_reports` — report a user, optionally attaching a signed
  voice clip.

  Request: `Authorization: Bearer <auth JWT>`; query params `room_id`, `target_sub`, `reason`
  (`grooming_minor` | `extortion_crime` | `harassment` | `nsfw_in_all_ages`), `request_id`
  (client-chosen idempotency key, 8-64 chars `[A-Za-z0-9_.-]`); body = raw `VoiceReportClip`
  protobuf (`alchemy-protocol`), or **empty** for a report without audio.

  Guarantees: see `World.Moderation.VoiceReports` (verify first, accepted = durable, idempotent)
  and `World.Moderation.VoiceReportVerifier` (attribution against the issuance ledger +
  Ed25519). The body is read only here, after auth and rate limiting, with a byte / time bound
  (`WorldWeb.VoiceReportBody`).

  Non-guarantees: presence / hearing / speaking; there is no read-back route for clips.
  """

  # `action_fallback WorldWeb.FallbackController` comes from `use WorldWeb, :controller`.
  use WorldWeb, :controller

  alias World.Moderation.VoiceReports
  alias WorldWeb.VoiceReportBody

  @request_id_regex ~r/\A[A-Za-z0-9_.-]{8,64}\z/
  @sub_regex ~r/\A[A-Za-z0-9_-]{1,128}\z/

  def create(conn, params) do
    with {:ok, reporter} <- reporter(conn),
         {:ok, meta} <- parse_meta(params, reporter),
         {:ok, body, conn} <- VoiceReportBody.read(conn),
         {:ok, report} <-
           VoiceReports.submit(Map.merge(meta, %{reporter_sub: reporter, body: body})) do
      conn
      |> put_status(:created)
      |> json(%{report: report})
    end
  end

  defp reporter(conn) do
    case conn.assigns[:auth_sub] do
      sub when is_binary(sub) and sub != "" -> {:ok, sub}
      _ -> {:error, :anon_disabled}
    end
  end

  defp parse_meta(params, reporter) do
    request_id = params["request_id"]
    room_id = params["room_id"]
    target = params["target_sub"]
    reason = params["reason"]

    cond do
      not matches?(request_id, @request_id_regex) ->
        {:error, :invalid_request_id}

      World.RoomId.validate(room_id) != :ok ->
        {:error, :invalid_room_id}

      not matches?(target, @sub_regex) or target == reporter ->
        {:error, :invalid_target}

      reason not in VoiceReports.reasons() ->
        {:error, :invalid_report_reason}

      true ->
        {:ok, %{request_id: request_id, room_id: room_id, target_sub: target, reason: reason}}
    end
  end

  defp matches?(value, regex) when is_binary(value), do: Regex.match?(regex, value)
  defp matches?(_, _), do: false
end
