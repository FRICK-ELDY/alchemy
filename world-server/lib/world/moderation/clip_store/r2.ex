defmodule World.Moderation.ClipStore.R2 do
  @moduledoc """
  x0153: `ClipStore` on a **private** S3-compatible bucket (Cloudflare R2) with SigV4 over
  `:req` + `:crypto` (`World.Moderation.SigV4`); no new dependency.

  Config `:world, :voice_report_r2` (keyword): `:endpoint` (`https://…`), `:bucket`,
  `:access_key_id`, `:secret_access_key`, optional `:region` (default `"auto"`),
  `:req_options` (tests inject a `plug:`), `:allow_insecure_http` (dev S3 stand-ins only; runtime
  never sets it in prod).

  Guarantees: an `http://` endpoint is refused unless explicitly allowed (HTTPS transport);
  secrets never appear in return values or logs; only 2xx counts as success; a 404 on `delete` is
  success (idempotent).

  Non-guarantees: that the bucket is private, encrypted at rest, or that the credentials are
  least-privilege (operator checklist; `runtime.exs` requires an explicit acknowledgement); retry
  / backoff beyond the caller's retry (a failed `put` leaves the report `pending`).
  """
  @behaviour World.Moderation.ClipStore

  alias World.Moderation.SigV4

  @impl true
  def put(key, bytes) do
    case request(:put, key, bytes, [{"content-type", "application/octet-stream"}]) do
      {:ok, status, _body} when status in 200..299 -> :ok
      {:ok, status, _body} -> {:error, {:backend, {:status, status}}}
      {:error, _} = err -> err
    end
  end

  @impl true
  def get(key) do
    case request(:get, key, "", []) do
      {:ok, 200, body} when is_binary(body) -> {:ok, body}
      {:ok, 404, _body} -> {:error, :not_found}
      {:ok, status, _body} -> {:error, {:backend, {:status, status}}}
      {:error, _} = err -> err
    end
  end

  @impl true
  def delete(key) do
    case request(:delete, key, "", []) do
      {:ok, status, _body} when status in 200..299 or status == 404 -> :ok
      {:ok, status, _body} -> {:error, {:backend, {:status, status}}}
      {:error, _} = err -> err
    end
  end

  defp request(method, key, payload, headers) do
    with {:ok, cfg} <- config() do
      uri = URI.parse(String.trim_trailing(cfg.endpoint, "/") <> "/" <> cfg.bucket <> "/" <> key)
      signed = SigV4.sign(Atom.to_string(method), uri, headers, payload, cfg, DateTime.utc_now())

      opts =
        [
          method: method,
          url: URI.to_string(uri),
          headers: signed,
          body: payload,
          retry: false,
          decode_body: false,
          receive_timeout: 30_000,
          connect_options: [timeout: 5_000]
        ]
        |> Keyword.merge(cfg.req_options)

      case Req.request(opts) do
        {:ok, %Req.Response{status: status, body: body}} -> {:ok, status, body}
        {:error, exception} -> {:error, {:backend, Exception.message(exception)}}
      end
    end
  end

  defp config do
    raw = Application.get_env(:world, :voice_report_r2)

    with true <- is_list(raw) or is_map(raw),
         raw = Map.new(raw),
         {:ok, endpoint} <- fetch(raw, :endpoint),
         {:ok, bucket} <- fetch(raw, :bucket),
         {:ok, akid} <- fetch(raw, :access_key_id),
         {:ok, secret} <- fetch(raw, :secret_access_key),
         :ok <- check_transport(endpoint, Map.get(raw, :allow_insecure_http, false)),
         :ok <- check_bucket(bucket) do
      {:ok,
       %{
         endpoint: endpoint,
         bucket: bucket,
         access_key_id: akid,
         secret_access_key: secret,
         region: Map.get(raw, :region, "auto"),
         req_options: Map.get(raw, :req_options, [])
       }}
    else
      _ -> {:error, :not_configured}
    end
  end

  defp fetch(raw, key) do
    case Map.get(raw, key) do
      v when is_binary(v) and v != "" -> {:ok, v}
      _ -> :error
    end
  end

  # https always; http only for an explicit dev stand-in. The endpoint must be a bare origin
  # (host, optional port; no userinfo / path / query / fragment) so the signed URL is exactly
  # `<endpoint>/<bucket>/<key>`.
  defp check_transport(endpoint, allow_http) do
    case URI.parse(endpoint) do
      %URI{scheme: scheme, host: host, userinfo: nil, query: nil, fragment: nil, path: path}
      when is_binary(host) and host != "" and path in [nil, "", "/"] ->
        if scheme == "https" or (scheme == "http" and allow_http == true), do: :ok, else: :error

      _ ->
        :error
    end
  end

  # S3 / R2 bucket naming: 3–63 chars of lowercase letters, digits, `.` and `-`.
  defp check_bucket(bucket),
    do: if(Regex.match?(~r/\A[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]\z/, bucket), do: :ok, else: :error)
end
