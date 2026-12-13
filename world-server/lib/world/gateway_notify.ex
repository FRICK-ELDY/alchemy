defmodule World.GatewayNotify do
  @moduledoc """
  world → WT Gateway S2S revoke (x015c / D18).

  Guarantees: after kick / deny is committed, `revoke/3` best-effort delivers
  `{room_id, sub, reason}` so Gateway can close matching **authenticated**
  `(sub, room_id)` WT sessions immediately (`session_revoked`). Stub mode
  delivers synchronously for ExUnit. HTTP mode posts to
  `{wt_gateway_internal_url}/internal/v1/wt/revoke` with
  `x-alchemy-internal-token`.

  Non-guarantees: Gateway availability / sub-second global reach; durable outbox
  retry (kick HTTP stays 200 if notify fails); live Gateway HTTP listener + token
  verification (request shape matches `alchemy_wt_gateway::RevokeRequest`; wire
  auth **before** exposing the route — unauthenticated revoke is mass WT cut);
  native mTLS instantaneous revoke.

  Token: prefer `:wt_gateway_internal_token`. If unset, falls back to
  `:auth_internal_token` (same secret as relation_changed / AuthAccess) — that
  widens blast radius if the token leaks; set a dedicated Gateway token in prod.
  """

  require Logger

  @http_timeout_ms 750

  @doc """
  Notify Gateway to close Web Guest sessions for `sub` in `room_id`.

  Always returns `:ok` to the caller (kick must not fail closed on notify).
  HTTP delivery is fire-and-forget (`Task.start`) so owner kick/denied stays snappy.
  """
  @spec revoke(String.t(), String.t(), String.t()) :: :ok
  def revoke(room_id, sub, reason \\ "kick")
      when is_binary(room_id) and is_binary(sub) and is_binary(reason) do
    revoke_many(room_id, [sub], reason)
  end

  @doc """
  Best-effort revoke for many subs (one Task in HTTP mode — avoids N Task.start).
  """
  @spec revoke_many(String.t(), [String.t()], String.t()) :: :ok
  def revoke_many(room_id, subs, reason)
      when is_binary(room_id) and is_list(subs) and is_binary(reason) do
    payloads = build_payloads(room_id, subs, reason)
    dispatch_payloads(payloads)
  end

  @doc false
  @spec http_deliver(map()) :: :ok | {:error, term()}
  def http_deliver(%{room_id: room_id, sub: sub, reason: reason})
      when is_binary(room_id) and is_binary(sub) and is_binary(reason) do
    with {:ok, base} <- require_config_url(),
         {:ok, token} <- require_config_token() do
      post_revoke(base, token, room_id, sub, reason)
    end
  end

  defp build_payloads(room_id, subs, reason) do
    for sub <- subs, is_binary(sub) and sub != "" do
      %{room_id: room_id, sub: sub, reason: reason}
    end
  end

  defp dispatch_payloads([]), do: :ok

  defp dispatch_payloads(payloads) do
    case Application.get_env(:world, :gateway_notify_mode, :http) do
      :stub -> deliver_stub(payloads)
      :http -> deliver_http_async(payloads)
      :noop -> :ok
      other -> warn_unknown_mode(other)
    end
  end

  defp deliver_stub(payloads) do
    Enum.each(payloads, &stub_notify/1)
    :ok
  end

  defp deliver_http_async(payloads) do
    _ = Task.start(fn -> Enum.each(payloads, &deliver_one_http/1) end)
    :ok
  end

  defp deliver_one_http(payload) do
    case http_deliver(payload) do
      :ok ->
        :ok

      {:error, err} ->
        Logger.warning(
          "GatewayNotify.revoke failed room_id=#{payload.room_id} sub=#{payload.sub} err=#{format_err(err)}"
        )

        :ok
    end
  end

  defp warn_unknown_mode(other) do
    Logger.warning("GatewayNotify unknown mode=#{inspect(other)}")
    :ok
  end

  defp require_config_url do
    case Application.get_env(:world, :wt_gateway_internal_url) do
      base when is_binary(base) and base != "" -> {:ok, base}
      _ -> {:error, :wt_gateway_internal_url_unset}
    end
  end

  defp require_config_token do
    case gateway_internal_token() do
      token when is_binary(token) and token != "" -> {:ok, token}
      _ -> {:error, :wt_gateway_internal_token_unset}
    end
  end

  defp post_revoke(base, token, room_id, sub, reason) do
    url = String.trim_trailing(base, "/") <> "/internal/v1/wt/revoke"

    case Req.post(url,
           headers: [
             {"x-alchemy-internal-token", token},
             {"content-type", "application/json"}
           ],
           json: %{room_id: room_id, sub: sub, reason: reason},
           receive_timeout: @http_timeout_ms,
           connect_options: [timeout: @http_timeout_ms]
         ) do
      {:ok, %{status: status}} when status in 200..299 -> :ok
      {:ok, %{status: status}} -> {:error, {:unexpected_status, status}}
      {:error, err} -> {:error, err}
    end
  end

  defp format_err({:unexpected_status, status}), do: "unexpected_status=#{status}"
  defp format_err(err), do: inspect(err)

  defp gateway_internal_token do
    case Application.get_env(:world, :wt_gateway_internal_token) do
      token when is_binary(token) and token != "" -> token
      _ -> Application.get_env(:world, :auth_internal_token)
    end
  end

  defp stub_notify(%{room_id: room_id, sub: sub, reason: reason}) do
    case Application.get_env(:world, :gateway_notify_stub) do
      fun when is_function(fun, 1) ->
        fun.(%{room_id: room_id, sub: sub, reason: reason})
        :ok

      pid when is_pid(pid) ->
        send(pid, {:gateway_revoke, room_id, sub, reason})
        :ok

      _ ->
        :ok
    end
  end
end
