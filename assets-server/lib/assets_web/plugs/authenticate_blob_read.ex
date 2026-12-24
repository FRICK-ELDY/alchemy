defmodule AssetsWeb.Plugs.AuthenticateBlobRead do
  @moduledoc """
  Dual-mode authentication plug for `GET /api/v1/blobs/:blake3` (s-1116).

  Guarantees:
  - When an `Authorization` header is present, delegates strictly to
    `AssetsWeb.Plugs.AuthenticateUser` (invalid Bearer tokens fail closed with 401
    and never fall back to federated/public read).
  - When no `Authorization` header is present, sets `:auth_sub` to `nil` so
    `BlobController.show/2` evaluates only the minimal federated read boundary
    (approved federated World `X-Alchemy-Place-Read` or explicit `PublicRead` blob;
    all other requests fail closed with 401/403).

  Non-guarantees:
  - Write paths (`POST /api/v1/blobs`, Drive, VCS, Quota, SpawnTicket), which remain
    strictly behind `AssetsWeb.Plugs.AuthenticateUser`.
  """

  import Plug.Conn

  alias AssetsWeb.Plugs.AuthenticateUser

  def init(opts), do: opts

  def call(conn, opts) do
    case get_req_header(conn, "authorization") do
      [] ->
        assign(conn, :auth_sub, nil)

      _present ->
        AuthenticateUser.call(conn, opts)
    end
  end
end
