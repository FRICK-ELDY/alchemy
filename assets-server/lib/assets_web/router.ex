defmodule AssetsWeb.Router do
  use AssetsWeb, :router

  pipeline :user_auth do
    plug AssetsWeb.Plugs.AuthenticateUser
  end

  # s-1116: Bearer present -> strict AuthenticateUser; absent -> federated PlaceRead / PublicRead boundary.
  pipeline :blob_read_auth do
    plug AssetsWeb.Plugs.AuthenticateBlobRead
  end

  # x00d9: IP×sub RL on heavy write paths only (must follow :user_auth for auth_sub).
  # s-966: also enforces IP-only RL for unauthenticated GET /api/v1/operator.
  pipeline :rate_limited do
    plug AssetsWeb.Plugs.RateLimit
  end

  scope "/api/v1", AssetsWeb do
    pipe_through [:rate_limited]

    get "/operator", OperatorController, :show
  end

  scope "/api/v1", AssetsWeb do
    pipe_through [:blob_read_auth, :rate_limited]

    get "/blobs/:blake3", BlobController, :show
  end

  scope "/api/v1", AssetsWeb do
    pipe_through [:user_auth]

    get "/quota", QuotaController, :show
    # x006d / x006e: Drive list + take-out resolve + put-back save_prefab.
    get "/drive/nodes", DriveController, :index
    post "/drive/take_out", DriveController, :take_out
    post "/drive/put_back", DriveController, :put_back
  end

  scope "/api/v1", AssetsWeb do
    pipe_through [:user_auth, :rate_limited]

    post "/blobs", BlobController, :create
    # x0054 / x006f: inventory path alias (same upload as /blobs; owned Grant always).
    post "/inventory/blobs", BlobController, :create_inventory
    # x00b5: Grant-backed SpawnTicket for world scene/overlay append.
    post "/spawn_tickets", SpawnTicketController, :create
    # s-1155: account-scoped equipped avatar persistence (SSoT; owner + Grant checked).
    get "/profile/equipped_avatar", ProfileController, :show_equipped_avatar
    put "/profile/equipped_avatar", ProfileController, :put_equipped_avatar
    delete "/profile/equipped_avatar", ProfileController, :delete_equipped_avatar
    # x00cd / s-1105: Spatial VCS promote / negotiate / push (owner JWT; blobs via POST /blobs).
    post "/drive/nodes/:node_id/promote_vcs", VcsController, :promote_prefab
    post "/vcs/repos/:repo_id/negotiate", VcsController, :negotiate
    post "/vcs/repos/:repo_id/push", VcsController, :push
  end

  scope "/", AssetsWeb do
    get "/health", HealthController, :index
    get "/ready", HealthController, :ready
    get "/.well-known/jwks.json", JwksController, :index
  end
end
