defmodule Assets.Http.BoundedGet do
  @moduledoc """
  Streaming size-bounded HTTP GET helper built on `Req` (issue #1136).

  Guarantees:
  - Enforces `max_body_bytes` incrementally via `Req`'s `into:` callback, halting
    the stream as soon as received bytes exceed the limit so an oversized response
    cannot exhaust memory or monopolize a GenServer.
  - Always disables redirects (`redirect: false`), retries (`retry: false`),
    transparent decompression (`compressed: false`), and automatic body decoding
    (`decode_body: false`).

  Non-guarantees:
  - URL validation / SSRF filtering (callers must validate URLs before calling).
  - HTTP status interpretation (returns `{:ok, %{status: status, body: body}}`
    for any completed response within `max_body_bytes`).
  """

  @default_timeout_ms 3_000

  @type result ::
          {:ok, %{status: non_neg_integer(), body: binary()}}
          | {:error, :body_too_large | term()}

  @doc """
  Performs a size-bounded streaming HTTP GET to `url`.

  Required options:
  - `:max_body_bytes` — positive integer byte cap for the response body.

  Optional options:
  - `:headers` — list of `{name, value}` tuples (default `[]`).
  - `:timeout_ms` — connect and receive timeout in milliseconds (default `3_000`).
  - `:plug` — `Req` plug option for testing (omitted in production).
  """
  @spec get(String.t(), keyword()) :: result()
  def get(url, opts) when is_binary(url) and is_list(opts) do
    max_bytes = Keyword.fetch!(opts, :max_body_bytes)
    true = is_integer(max_bytes) and max_bytes > 0

    headers =
      opts
      |> Keyword.get(:headers, [])
      |> ensure_identity_accept_encoding()

    timeout_ms = Keyword.get(opts, :timeout_ms, @default_timeout_ms)
    true = is_integer(timeout_ms) and timeout_ms > 0

    into_fun = fn {:data, chunk}, {req, resp} ->
      size = Req.Response.get_private(resp, :bounded_size, 0)
      next_size = size + byte_size(chunk)

      if next_size > max_bytes do
        halted_resp =
          resp
          |> Req.Response.put_private(:bounded_chunks, [])
          |> Req.Response.put_private(:body_too_large, true)

        {:halt, {req, halted_resp}}
      else
        chunks = Req.Response.get_private(resp, :bounded_chunks, [])

        next_resp =
          resp
          |> Req.Response.put_private(:bounded_size, next_size)
          |> Req.Response.put_private(:bounded_chunks, [chunk | chunks])

        {:cont, {req, next_resp}}
      end
    end

    req_opts =
      [
        headers: headers,
        connect_options: [timeout: timeout_ms],
        receive_timeout: timeout_ms,
        request_timeout: timeout_ms,
        retry: false,
        redirect: false,
        compressed: false,
        decode_body: false,
        into: into_fun
      ]
      |> maybe_put_plug(Keyword.get(opts, :plug))

    case Req.get(url, req_opts) do
      {:ok, %Req.Response{} = resp} ->
        if Req.Response.get_private(resp, :body_too_large, false) do
          {:error, :body_too_large}
        else
          body =
            resp
            |> Req.Response.get_private(:bounded_chunks, [])
            |> Enum.reverse()
            |> IO.iodata_to_binary()

          {:ok, %{status: resp.status, body: body}}
        end

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp ensure_identity_accept_encoding(headers) do
    has_accept_encoding? =
      Enum.any?(headers, fn {k, _v} -> String.downcase(to_string(k)) == "accept-encoding" end)

    if has_accept_encoding?, do: headers, else: [{"accept-encoding", "identity"} | headers]
  end

  defp maybe_put_plug(req_opts, nil), do: req_opts
  defp maybe_put_plug(req_opts, plug), do: Keyword.put(req_opts, :plug, plug)
end
