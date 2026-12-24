defmodule WorldWeb.RoomPlaceController do
  @moduledoc """
  Room PlaceRead and PlaceHashes HTTP API (`create_place_read`, `show_place_hashes`).

  Guarantees:
  - `create_place_read/2` requires a valid Room Token for `room_id` plus a verified
    `world_seal` (ManifestSeal) whose room/revision/manifest_blake3 match cached
    `World.PlaceHashes`.
  - `show_place_hashes/2` validates PlaceRead JWT room binding before returning
    cached allowlist hashes.

  Non-guarantees: room CRUD, host handover, or scene mutation.
  """

  use WorldWeb, :controller

  require Logger

  import WorldWeb.RoomAuthHelpers,
    only: [
      fetch_bearer: 1,
      require_room_token: 2
    ]

  alias World.ManifestSeal
  alias World.PlaceHashes
  alias World.PlaceRead
  alias World.Rooms
  alias World.Token
  alias World.Verifier

  @place_read_passthrough [
    :missing_bearer,
    :room_mismatch,
    :missing_world_seal,
    :seal_room_mismatch,
    :revision_mismatch,
    :extra_blake3_disabled,
    :invalid_extra_blake3,
    :place_hashes_unavailable,
    :seal_expired,
    :invalid_seal_exp,
    :room_not_found,
    :invalid_room_id,
    :storage_error,
    :ripple_rejected,
    :ripple_verification_failed
  ]

  @doc """
  x006b: issue PlaceRead JWT. Authorization is any Room Token for `room_id`.
  Body requires `world_seal` (ManifestSeal). `extra_blake3` must be absent/empty
  (arbitrary hash carriage disabled until take-out ownership binding).
  Allowlist comes from PlaceHashes captured at seal time — not live scene reload.
  """
  def create_place_read(conn, %{"room_id" => room_id} = params) do
    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, room_claims} <- Token.verify(bearer),
         :ok <- require_room_token(room_claims, room_id),
         {:ok, world_seal} <- require_world_seal(params),
         {:ok, seal_claims} <- verify_world_seal(world_seal),
         :ok <- match_seal_room(seal_claims, room_id),
         {:ok, revision} <- seal_revision(seal_claims),
         {:ok, host_generation} <- seal_host_generation(seal_claims),
         {:ok, manifest_blake3} <- seal_manifest_blake3(seal_claims),
         {:ok, extra} <- PlaceRead.parse_extra_blake3(Map.get(params, "extra_blake3")),
         {:ok, seal_exp} <- PlaceRead.seal_exp_from_claims(seal_claims),
         {:ok, scene_blake3s} <- PlaceHashes.resolve(room_id, revision, manifest_blake3),
         {:ok, room} <- Rooms.get(room_id),
         :ok <-
           Verifier.check_ripple(room_id, :grant, %{
             operation: :place_read,
             actor_sub: room_claims["sub"],
             owner_sub: room.owner_sub,
             role: room_claims["role"],
             revision: revision,
             host_generation: host_generation,
             manifest_blake3: manifest_blake3,
             blake3_count: length(scene_blake3s),
             extra_blake3: extra,
             denied_subs: Rooms.denied_subs(room)
           }),
         :ok <- touch_place_hashes(room_id, revision, manifest_blake3, seal_exp),
         {:ok, place_read, expires_in} <-
           PlaceRead.generate(
             room_id,
             room_claims["sub"],
             revision,
             host_generation,
             manifest_blake3,
             extra,
             seal_exp
           ) do
      json(conn, %{
        place_read: place_read,
        expires_in: expires_in,
        room_id: room_id,
        revision: revision,
        host_generation: host_generation,
        manifest_blake3: manifest_blake3,
        blake3_count: length(scene_blake3s),
        extra_blake3: [],
        token_type: "Bearer"
      })
    else
      {:error, reason} -> normalize_create_place_read_error(reason)
    end
  end

  defp normalize_create_place_read_error({:invalid_world_seal, reason} = tagged) do
    Logger.warning("place_read invalid world_seal: #{inspect(reason)}")
    {:error, tagged}
  end

  defp normalize_create_place_read_error(:not_found), do: {:error, :room_not_found}

  defp normalize_create_place_read_error(reason) when reason in @place_read_passthrough,
    do: {:error, reason}

  defp normalize_create_place_read_error(reason) do
    Logger.warning("place_read issue failed: #{inspect(reason)}")
    {:error, :invalid_place_read_request}
  end

  @doc """
  x006b: return seal-time scene blake3s for a PlaceRead identity.
  Authorization must be a PlaceRead JWT for `room_id`.
  """
  def show_place_hashes(conn, %{"room_id" => room_id}) do
    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- PlaceRead.verify(bearer),
         :ok <- match_place_read_room(claims, room_id),
         {:ok, revision} <- seal_revision(claims),
         {:ok, manifest_blake3} <- seal_manifest_blake3(claims),
         {:ok, blake3s} <- PlaceHashes.resolve(room_id, revision, manifest_blake3) do
      json(conn, %{
        room_id: room_id,
        revision: revision,
        host_generation: claims["host_generation"],
        manifest_blake3: manifest_blake3,
        blake3s: blake3s,
        extra_blake3: []
      })
    else
      {:error, reason} -> normalize_place_hashes_error(reason)
    end
  end

  defp normalize_place_hashes_error(:missing_bearer), do: {:error, :missing_place_read}

  defp normalize_place_hashes_error(:not_found), do: {:error, :room_not_found}

  defp normalize_place_hashes_error(reason)
       when reason in [
              :room_mismatch,
              :place_hashes_unavailable,
              :revision_mismatch,
              :storage_error
            ],
       do: {:error, reason}

  defp normalize_place_hashes_error(reason) do
    Logger.warning("place_hashes failed: #{inspect(reason)}")
    {:error, :invalid_place_read}
  end

  defp require_world_seal(%{"world_seal" => token})
       when is_binary(token) and byte_size(token) > 0,
       do: {:ok, token}

  defp require_world_seal(_), do: {:error, :missing_world_seal}

  defp touch_place_hashes(room_id, revision, manifest_blake3, seal_exp) do
    case PlaceHashes.touch_until(room_id, revision, manifest_blake3, seal_exp) do
      :ok -> :ok
      :miss -> {:error, :place_hashes_unavailable}
      {:error, :seal_expired} = err -> err
    end
  end

  # Tag seal verify failures so Room Token Joken lists are not mistaken for bad seals.
  # Exp failures map to :seal_expired for a stable client contract.
  defp verify_world_seal(token) do
    case ManifestSeal.verify(token) do
      {:ok, claims} ->
        {:ok, claims}

      {:error, reason} ->
        if exp_claim_failure?(reason) do
          {:error, :seal_expired}
        else
          {:error, {:invalid_world_seal, reason}}
        end
    end
  end

  defp exp_claim_failure?(reason) when is_list(reason) do
    Keyword.get(reason, :claim) == "exp" or
      Enum.any?(reason, fn
        {:claim, "exp"} -> true
        _ -> false
      end)
  end

  defp exp_claim_failure?(:expired), do: true
  defp exp_claim_failure?({:error, :expired}), do: true
  defp exp_claim_failure?(_), do: false

  defp match_seal_room(%{"room_id" => seal_room}, room_id) do
    if seal_room == room_id, do: :ok, else: {:error, :seal_room_mismatch}
  end

  defp match_seal_room(_, _), do: {:error, :seal_room_mismatch}

  defp match_place_read_room(%{"room_id" => token_room}, room_id) do
    if token_room == room_id, do: :ok, else: {:error, :room_mismatch}
  end

  defp match_place_read_room(_, _), do: {:error, :room_mismatch}

  defp seal_revision(%{"revision" => rev}) when is_integer(rev) and rev >= 0, do: {:ok, rev}
  defp seal_revision(_), do: {:error, :invalid_revision}

  defp seal_host_generation(%{"host_generation" => gen})
       when is_integer(gen) and gen >= 1,
       do: {:ok, gen}

  defp seal_host_generation(_), do: {:error, :invalid_host_generation}

  defp seal_manifest_blake3(%{"manifest_blake3" => hex}) when is_binary(hex) do
    ManifestSeal.parse_blake3(hex)
  end

  defp seal_manifest_blake3(_), do: {:error, :invalid_manifest_blake3}
end
