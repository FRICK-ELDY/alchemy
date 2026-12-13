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
    payloads =
      for sub <- subs, is_binary(sub) and sub != "" do
        %{room_id: room_id, sub: sub, reason: reason}
      end

    if payloads == [] do
      :ok
    else
      case Application.get_env(:world, :gateway_notify_mode, :http) do
        :stub ->
          Enum.each(payloads, &stub_notify/1)
          :ok

        :http ->
          _ =
            Task.start(fn ->
              Enum.each(payloads, fn payload ->
                case http_deliver(payload) do
                  :ok ->
                    :ok

                  {:error, err} ->
                    Logger.warning(
                      "GatewayNotify.revoke failed room_id=#{payload.room_id} sub=#{payload.sub} err=#{format_err(err)}"
                    )

                    :ok
                end
              end)
            end)

          :ok

        :noop ->
          :ok

        other ->
          Logger.warning("GatewayNotify unknown mode=#{inspect(other)}")
          :ok
      end
    end
  end

  @doc false
  @spec http_deliver(map()) :: :ok | {:error, term()}
  def http_deliver(%{room_id: room_id, sub: sub, reason: reason} = _payload)
      when is_binary(room_id) and is_binary(sub) and is_binary(reason) do
    base = Application.get_env(:world, :wt_gateway_internal_url)
    token = gateway_internal_token()

    cond do
      not is_binary(base) or base == "" ->
        {:error, :wt_gateway_internal_url_unset}

      not is_binary(token) or token == "" ->
        {:error, :wt_gateway_internal_token_unset}

      true ->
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
          {:ok, %{status: status}} when status in 200..299 ->
            :ok

          {:ok, %{status: status}} ->
            {:error, {:unexpected_status, status}}

          {:error, err} ->
            {:error, err}
        end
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
    fun = Application.get_env(:world, :gateway_notify_stub)

    cond do
      is_function(fun, 1) ->
        fun.(%{room_id: room_id, sub: sub, reason: reason})
        :ok

      is_pid(fun) ->
        send(fun, {:gateway_revoke, room_id, sub, reason})
        :ok

      true ->
        :ok
    end
  end
end
