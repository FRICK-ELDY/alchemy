defmodule WorldWeb.Router do
  use WorldWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
  end

  pipeline :user_auth do
    plug WorldWeb.Plugs.AuthenticateUser
  end

  pipeline :rate_limited do
    plug WorldWeb.Plugs.RateLimit
  end

  pipeline :internal do
    plug WorldWeb.Plugs.InternalToken
  end

  pipeline :federation_s2s do
    plug WorldWeb.Plugs.FederationS2S
  end

  scope "/api/v1", WorldWeb do
    pipe_through [:api, :user_auth, :rate_limited]

    get "/rooms", RoomController, :index
    get "/rooms/:room_id", RoomController, :show
    post "/rooms", RoomController, :create
    post "/rooms/:room_id/tokens", RoomController, :create_token
    put "/rooms/:room_id/visibility", RoomController, :update_visibility
    # s-1115: owner opt-in consent for federated exhibit export (default false)
    put "/rooms/:room_id/federated_exhibit", RoomController, :update_federated_exhibit
    put "/rooms/:room_id/eligible_hosts", RoomController, :update_eligible_hosts
    # x0147: owner promotes content_rating (+ room_key rotate)
    put "/rooms/:room_id/content_rating", RoomController, :update_content_rating
    # x0105: owner kick deny-list
    put "/rooms/:room_id/denied", RoomController, :update_denied
    post "/rooms/:room_id/kick", RoomController, :kick
    post "/rooms/:room_id/handover", RoomHostController, :handover
    post "/rooms/:room_id/handover/accept", RoomHostController, :accept_handover
    post "/rooms/:room_id/takeover", RoomHostController, :takeover
    # x00a0: owner manual Room key revoke (no deny-list)
    post "/rooms/:room_id/room_key/rotate", RoomController, :rotate_room_key

    # x0153: report a user, optionally with a signed voice clip (body read after auth + rate limit)
    post "/moderation/voice_reports", VoiceReportController, :create

    # s-1115: A-side authenticated client read of cached federated exhibits (ETS-only)
    get "/federation/exhibits", FederationController, :index

    # s-1116: A-side authenticated client read of approved external Assets authorities (default [])
    get "/federation/asset-authorities", FederationController, :asset_authorities
  end

  # s-1115: B-side dedicated S2S exhibit export (separate from /internal/* and user Bearer)
  scope "/api/v1/federation/export", WorldWeb do
    pipe_through [:api, :rate_limited, :federation_s2s]

    get "/exhibits", FederationExportController, :index
  end

  # x00a0: auth → world friendship / follow revoke hook
  scope "/internal/v1", WorldWeb do
    pipe_through [:api, :internal]

    post "/relation_changed", RelationController, :changed
  end

  # x0025 / x0026: Bearer is host Room Token (not auth JWT).
  # x0084: operation-separated IP + room_id|jti rate limits (seal / scene / PlaceRead).
  scope "/api/v1", WorldWeb do
    pipe_through [:api, :rate_limited]

    # s-966: unauthenticated pre-connect operator metadata (IP rate-limited).
    get "/operator", OperatorController, :show

    post "/rooms/:room_id/host_keys", RoomHostController, :create_host_key
    post "/rooms/:room_id/manifest_seal", RoomSceneController, :create_manifest_seal
    get "/rooms/:room_id/scene", RoomSceneController, :show_scene
    # x00d2: lightweight room_key_epoch probe (any Room Token; no PoP).
    get "/rooms/:room_id/room_key_epoch", RoomController, :show_room_key_epoch
    # x006d: owner/editor persist mesh to canonical scene.
    post "/rooms/:room_id/scene/entries", RoomSceneController, :create_scene_entry
    # x007b: owner/editor remove canonical mesh.
    delete "/rooms/:room_id/scene/entries/:entity_id", RoomSceneController, :delete_scene_entry
    # x00b7: owner/editor merge session_overlay into canonical + clear overlay.
    post "/rooms/:room_id/scene/save", RoomSceneController, :create_scene_save
    # x009e: active-host temporary overlay (inventory / session props).
    post "/rooms/:room_id/overlay/entries", RoomSceneController, :create_overlay_entry

    delete "/rooms/:room_id/overlay/entries/:entity_id",
           RoomSceneController,
           :delete_overlay_entry

    # x006b: PlaceRead — any valid Room Token for the room + verified world_seal.
    post "/rooms/:room_id/place_read", RoomPlaceController, :create_place_read
    get "/rooms/:room_id/place_hashes", RoomPlaceController, :show_place_hashes
  end

  scope "/", WorldWeb do
    get "/health", HealthController, :index
    get "/ready", HealthController, :ready
    get "/.well-known/jwks.json", JwksController, :index
  end
end
