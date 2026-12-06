defmodule AlchemyClientIp do
  @moduledoc """
  Trusted-proxy client IP resolution for Alchemy auth/world/assets (x004b / x00d9).

  Guarantees: when `otp_app`'s `:trusted_proxies` is non-empty and peer matches,
  prefer `CF-Connecting-IP` then `X-Forwarded-For`; untrusted peers ignore those
  headers. Non-guarantees: Cloudflare Access; automatic proxy discovery.
  """

  @spec from_conn(Plug.Conn.t(), keyword()) :: String.t()
  def from_conn(%Plug.Conn{} = conn, opts) when is_list(opts) do
    otp_app = Keyword.fetch!(opts, :otp_app)
    peer = conn.remote_ip
    proxies = Application.get_env(otp_app, :trusted_proxies, [])

    if trusted_peer?(peer, proxies) do
      client_ip_behind_proxy(conn, peer, proxies)
    else
      format(peer)
    end
  end

  @doc """
  True when `otp_app` has a non-empty `:trusted_proxies` and the socket peer matches one.

  Used by callers that need to know whether `from_conn/2` could have been steered by a
  forwarding header (e.g. to record the peer TCP port only for direct connections).
  """
  @spec trusted_proxy_peer?(Plug.Conn.t(), keyword()) :: boolean()
  def trusted_proxy_peer?(%Plug.Conn{} = conn, opts) when is_list(opts) do
    otp_app = Keyword.fetch!(opts, :otp_app)

    trusted_peer?(conn.remote_ip, Application.get_env(otp_app, :trusted_proxies, []))
  end

  # Single decision point shared by IP resolution and `trusted_proxy_peer?/2`.
  defp trusted_peer?(_peer, []), do: false
  defp trusted_peer?(peer, proxies), do: trusted_proxy?(peer, proxies)

  defp client_ip_behind_proxy(conn, peer, proxies) do
    case cf_connecting_ip(conn) do
      {:ok, ip} ->
        format(ip)

      :error ->
        conn.req_headers
        |> RemoteIp.from(headers: ~w[x-forwarded-for], proxies: proxies)
        |> case do
          nil -> format(peer)
          ip -> format(ip)
        end
    end
  end

  defp cf_connecting_ip(conn) do
    case Plug.Conn.get_req_header(conn, "cf-connecting-ip") do
      [raw | _] ->
        raw = String.trim(raw)

        case :inet.parse_address(String.to_charlist(raw)) do
          {:ok, ip} -> {:ok, ip}
          {:error, _} -> :error
        end

      _ ->
        :error
    end
  end

  defp trusted_proxy?(peer, proxies) do
    Enum.any?(proxies, &proxy_match?(&1, peer))
  end

  defp proxy_match?(proxy, peer) do
    case RemoteIp.Block.parse(proxy) do
      {:ok, block} -> RemoteIp.Block.contains?(block, RemoteIp.Block.encode(peer))
      _ -> format(peer) == proxy
    end
  end

  defp format(ip) do
    ip
    |> :inet.ntoa()
    |> to_string()
  end
end
