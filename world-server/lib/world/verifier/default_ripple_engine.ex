defmodule World.Verifier.DefaultRippleEngine do
  @moduledoc """
  OSS default ripple engine: fail-closed permission invariants across `:save`,
  `:room_snapshot`, `:ownership`, and `:grant`.

  Guarantees:
  - `:save`: room `owner_sub` may despawn any canonical non-user-root entities
    (including a full wipe). Non-owner writers (`editor_subs`) may Save overlay
    merges / spawns / duplicates / patches, but **any** canonical non-user-root
    despawn is `{:reject, :canonical_despawn_forbidden}`. Missing `actor_sub`
    with a non-empty canonical despawn list is fail-closed reject.
  - `:room_snapshot`: requires non-empty `actor_sub` and `owner_sub`; canonical
    entry writes (`:append_scene_entry` / `:delete_scene_entry`) require `actor_sub`
    to be `owner_sub` or in `editor_subs`; `:manifest_seal` requires `actor_sub`
    to be `owner_sub` or `active_host_sub`.
  - `:ownership`: requires non-empty `actor_sub` and `owner_sub`; owner-only
    operations (`:set_visibility`, `:set_eligible_hosts`, `:set_editor_subs`,
    `:set_allow_federated_exhibit`, `:promote_content_rating`, `:kick`,
    `:set_denied_subs`, `:rotate_room_key`, or default) reject non-owners with
    `{:reject, :ownership_owner_required}`; host-succession operations
    (`:handover`, `:accept_handover`, `:takeover`) reject unauthorized
    escalation or denied actors/targets with `{:reject, :ownership_escalation_forbidden}`.
  - `:grant`: requires non-empty `actor_sub` and `owner_sub`; rejects denied
    non-owner actors (`{:reject, :grant_actor_denied}`), unknown roles or
    unauthorized `"host"` token grants (`{:reject, :grant_role_forbidden}`),
    and non-empty `extra_blake3` on `:place_read`
    (`{:reject, :grant_escalation_forbidden}`).

  Non-guarantees: proprietary ripple heuristics, statistical thresholds, or live
  Frame Spot-Check (plan B). Replace via `:world, :ripple_engine` for private
  plugins. `NoopRippleEngine` remains available for tests that need an
  always-`:ok` hook.
  """

  @behaviour World.Verifier.RippleEngine

  @impl true
  def verify_ripple(_room_id, :save, context) when is_map(context) do
    canonical_despawns = canonical_despawns(context)

    cond do
      canonical_despawns == [] ->
        :ok

      owner_actor?(context) ->
        :ok

      true ->
        {:reject, :canonical_despawn_forbidden}
    end
  end

  def verify_ripple(_room_id, :room_snapshot, context) when is_map(context) do
    with {:ok, actor} <- require_non_empty_sub(context, :actor_sub, :missing_actor_sub),
         {:ok, owner} <- require_non_empty_sub(context, :owner_sub, :missing_owner_sub) do
      verify_room_snapshot_actor(context_get(context, :operation), actor, owner, context)
    end
  end

  def verify_ripple(_room_id, :ownership, context) when is_map(context) do
    with {:ok, actor} <- require_non_empty_sub(context, :actor_sub, :missing_actor_sub),
         {:ok, owner} <- require_non_empty_sub(context, :owner_sub, :missing_owner_sub) do
      verify_ownership_operation(context_get(context, :operation), actor, owner, context)
    end
  end

  def verify_ripple(_room_id, :grant, context) when is_map(context) do
    with {:ok, actor} <- require_non_empty_sub(context, :actor_sub, :missing_actor_sub),
         {:ok, owner} <- require_non_empty_sub(context, :owner_sub, :missing_owner_sub),
         :ok <- reject_denied_grant_actor(actor, owner, context),
         :ok <- verify_grant_role(context_get(context, :operation), actor, owner, context) do
      verify_grant_operation(context_get(context, :operation), context)
    end
  end

  def verify_ripple(_room_id, kind, _context)
      when kind in [:save, :room_snapshot, :ownership, :grant],
      do: {:reject, :invalid_context}

  def verify_ripple(_room_id, _kind, _context), do: :ok

  # ── :room_snapshot invariants ──────────────────────────────────────────────

  defp verify_room_snapshot_actor(op, actor, owner, context)
       when op in [:append_scene_entry, :delete_scene_entry] do
    if actor == owner or actor in string_list(context, :editor_subs) do
      :ok
    else
      {:reject, :snapshot_actor_forbidden}
    end
  end

  defp verify_room_snapshot_actor(:manifest_seal, actor, owner, context) do
    active_host = optional_non_empty_sub(context, :active_host_sub)

    if actor == owner or (is_binary(active_host) and actor == active_host) do
      :ok
    else
      {:reject, :snapshot_actor_forbidden}
    end
  end

  defp verify_room_snapshot_actor(_op, actor, owner, context) do
    active_host = optional_non_empty_sub(context, :active_host_sub)

    if actor == owner or actor in string_list(context, :editor_subs) or
         (is_binary(active_host) and actor == active_host) do
      :ok
    else
      {:reject, :snapshot_actor_forbidden}
    end
  end

  # ── :ownership invariants ──────────────────────────────────────────────────

  defp verify_ownership_operation(:handover, actor, owner, context) do
    active_host = optional_non_empty_sub(context, :active_host_sub)

    caller_ok? =
      not denied_sub?(actor, owner, context) and
        (actor == owner or (is_binary(active_host) and actor == active_host))

    with true <- caller_ok?,
         :ok <- verify_handover_target(context_get(context, :target_sub), owner, context) do
      :ok
    else
      _ -> {:reject, :ownership_escalation_forbidden}
    end
  end

  defp verify_ownership_operation(:accept_handover, actor, owner, context) do
    candidate = optional_non_empty_sub(context, :handover_candidate_sub)

    if not denied_sub?(actor, owner, context) and is_binary(candidate) and actor == candidate do
      :ok
    else
      {:reject, :ownership_escalation_forbidden}
    end
  end

  defp verify_ownership_operation(:takeover, actor, owner, context) do
    eligible? = actor == owner or actor in string_list(context, :eligible_host_subs)

    if not denied_sub?(actor, owner, context) and eligible? do
      :ok
    else
      {:reject, :ownership_escalation_forbidden}
    end
  end

  defp verify_ownership_operation(_op, actor, owner, _context) do
    if actor == owner do
      :ok
    else
      {:reject, :ownership_owner_required}
    end
  end

  defp verify_handover_target(nil, _owner, _context), do: :ok

  defp verify_handover_target(target, owner, context)
       when is_binary(target) and target != "" do
    eligible? = target == owner or target in string_list(context, :eligible_host_subs)

    if not denied_sub?(target, owner, context) and eligible? do
      :ok
    else
      {:reject, :ownership_escalation_forbidden}
    end
  end

  defp verify_handover_target(_target, _owner, _context),
    do: {:reject, :ownership_escalation_forbidden}

  # ── :grant invariants ──────────────────────────────────────────────────────

  defp reject_denied_grant_actor(actor, owner, context) do
    if denied_sub?(actor, owner, context) do
      {:reject, :grant_actor_denied}
    else
      :ok
    end
  end

  defp verify_grant_role(op, actor, owner, context) do
    do_verify_grant_role(op, context_get(context, :role), actor, owner, context)
  end

  defp do_verify_grant_role(_op, "guest", _actor, _owner, _context), do: :ok
  defp do_verify_grant_role(:place_read, "host", _actor, _owner, _context), do: :ok

  defp do_verify_grant_role(_op, "host", actor, owner, context) do
    active_host = optional_non_empty_sub(context, :active_host_sub)

    if actor == owner or (is_binary(active_host) and actor == active_host) do
      :ok
    else
      {:reject, :grant_role_forbidden}
    end
  end

  defp do_verify_grant_role(_op, _other, _actor, _owner, _context),
    do: {:reject, :grant_role_forbidden}

  defp verify_grant_operation(:place_read, context) do
    case context_get(context, :extra_blake3) do
      nil -> :ok
      [] -> :ok
      _other -> {:reject, :grant_escalation_forbidden}
    end
  end

  defp verify_grant_operation(_op, _context), do: :ok

  # ── Shared helpers ─────────────────────────────────────────────────────────

  defp owner_actor?(context) do
    actor = context_get(context, :actor_sub)
    owner = context_get(context, :owner_sub)
    is_binary(actor) and is_binary(owner) and actor != "" and actor == owner
  end

  defp require_non_empty_sub(context, key, reject_reason) do
    case context_get(context, key) do
      sub when is_binary(sub) and sub != "" -> {:ok, sub}
      _ -> {:reject, reject_reason}
    end
  end

  defp optional_non_empty_sub(context, key) do
    case context_get(context, key) do
      sub when is_binary(sub) and sub != "" -> sub
      _ -> nil
    end
  end

  defp denied_sub?(sub, owner, context) do
    sub != owner and sub in string_list(context, :denied_subs)
  end

  defp string_list(context, key) do
    case context_get(context, key) do
      list when is_list(list) -> Enum.filter(list, &is_binary/1)
      _ -> []
    end
  end

  defp canonical_despawns(context) do
    case context_get(context, :canonical_despawns) do
      list when is_list(list) -> list
      _ -> []
    end
  end

  defp context_get(context, key) when is_atom(key) do
    case Map.fetch(context, key) do
      {:ok, value} -> value
      :error -> Map.get(context, Atom.to_string(key))
    end
  end
end
