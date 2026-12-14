defmodule WorldWeb.Plugs.WebGuestStatic do
  @moduledoc """
  x0167: serve `client/web-guest/static/public` with x015e public-edge headers.

  Enabled when `:world, :web_guest_static_dir` is a non-empty existing directory
  (`WEB_GUEST_STATIC_DIR`). When unset or missing, the plug is a no-op (API-only).
  """

  @behaviour Plug

  import Plug.Conn

  # Keep in lockstep with client/web-guest/static/public/_headers (CI asserts).
  @csp "default-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'none'; form-action 'self'; img-src 'self' data:; font-src 'self'; style-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' https: wss:; worker-src 'self'; require-trusted-types-for 'script'; trusted-types alchemy-web-guest"

  @shell_no_store ~w(index.html shell.js preview.css)
  # Never shadow world API / health / JWKS (even if a same-named file exists under public/).
  @reserved_first ~w(api internal health ready .well-known)

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    case static_root() do
      nil ->
        conn

      root ->
        if reserved_path?(conn.path_info) do
          conn
        else
          conn
          |> maybe_rewrite_index()
          |> maybe_serve(root)
        end
    end
  end

  defp reserved_path?([first | _]) when first in @reserved_first, do: true
  defp reserved_path?(_), do: false

  @doc false
  def csp_value, do: @csp

  defp static_root do
    case Application.get_env(:world, :web_guest_static_dir) do
      dir when is_binary(dir) and dir != "" ->
        if File.dir?(dir), do: dir, else: nil

      _ ->
        nil
    end
  end

  defp maybe_rewrite_index(%Plug.Conn{method: method, path_info: []} = conn)
       when method in ["GET", "HEAD"] do
    %{conn | path_info: ["index.html"]}
  end

  defp maybe_rewrite_index(conn), do: conn

  defp maybe_serve(%Plug.Conn{method: method} = conn, root)
       when method in ["GET", "HEAD"] do
    segments = conn.path_info

    if Enum.any?(segments, &(&1 in [".", ".."])) do
      conn
    else
      path = Path.join([root | segments])

      if safe_under_root?(root, path) and File.regular?(path) do
        conn
        |> put_edge_headers()
        |> put_resp_content_type(MIME.from_path(path))
        |> send_file(200, path)
        |> halt()
      else
        conn
      end
    end
  end

  defp maybe_serve(conn, _root), do: conn

  defp safe_under_root?(root, path) do
    root_exp = Path.expand(root)
    path_exp = Path.expand(path)
    String.starts_with?(path_exp, root_exp <> "/") or path_exp == root_exp
  end

  defp put_edge_headers(conn) do
    conn
    |> put_resp_header("content-security-policy", @csp)
    |> put_resp_header("cross-origin-opener-policy", "same-origin")
    |> put_resp_header("cross-origin-embedder-policy", "require-corp")
    |> put_resp_header("x-content-type-options", "nosniff")
    |> put_resp_header("referrer-policy", "no-referrer")
    |> put_resp_header(
      "permissions-policy",
      "camera=(), microphone=(), geolocation=()"
    )
    |> put_cache_control()
  end

  defp put_cache_control(conn) do
    file = List.last(conn.path_info) || ""

    cond do
      file in @shell_no_store or conn.path_info == ["index.html"] ->
        put_resp_header(conn, "cache-control", "no-store")

      match?(["assets" | _], conn.path_info) ->
        put_resp_header(conn, "cache-control", "public, max-age=31536000, immutable")

      true ->
        put_resp_header(conn, "cache-control", "no-store")
    end
  end
end
