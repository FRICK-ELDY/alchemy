defmodule AuthWeb.Router do
  use AuthWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
  end

  pipeline :rate_limited do
    plug AuthWeb.Plugs.RateLimit
  end

  pipeline :authenticated do
    plug AuthWeb.Plugs.Authenticate
  end

  pipeline :internal do
    plug AuthWeb.Plugs.InternalToken
  end

  scope "/api/v1", AuthWeb do
    pipe_through [:api, :rate_limited]

    get "/operator", OperatorController, :show
  end

  scope "/api/v1/auth", AuthWeb do
    pipe_through [:api, :rate_limited]

    post "/register", AuthController, :register
    post "/login", AuthController, :login
    post "/refresh", AuthController, :refresh
    post "/verify-email", AuthController, :verify_email
    post "/resend-verification", AuthController, :resend_verification
    post "/forgot-password", AuthController, :forgot_password
    post "/reset-password", AuthController, :reset_password
  end

  scope "/api/v1/auth", AuthWeb do
    pipe_through [:api, :authenticated]

    post "/logout", AuthController, :logout
    post "/change-password", AuthController, :change_password
    post "/deactivate", AuthController, :deactivate
    get "/me", AuthController, :me
    # x014a: Terms re-consent. Any `tos_version` in the Bearer JWT authenticates (a stale holder
    # must be able to recover). No dedicated rate-limit bucket: authenticated, one row write.
    get "/tos", AuthController, :show_tos
    post "/tos", AuthController, :accept_tos
  end

  # x0033: Follow / Friendship (Bearer user JWT)
  # x0043: rate_limited after authenticate (user + IP buckets)
  scope "/api/v1/social", AuthWeb do
    pipe_through [:api, :authenticated, :rate_limited]

    post "/follows/:user_id", SocialController, :follow
    delete "/follows/:user_id", SocialController, :unfollow
    post "/friend-requests/:user_id", SocialController, :request_friend
    post "/friend-requests/:user_id/accept", SocialController, :accept_friend
    post "/friend-requests/:user_id/reject", SocialController, :reject_friend
    delete "/friends/:user_id", SocialController, :unfriend
  end

  # x0152: bounded "which of these peers are my friends" read (personal-space shield).
  # Not under `:rate_limited`: that bucket is the shared Follow / Friendship **mutate** budget
  # (30/min per user, 60/min per IP) and a polling read must not eat it. Same precedent as
  # `GET /auth/me` / `/auth/tos`: authenticated, ≤64 ids, one friend-list query. No dedicated
  # request-rate bucket yet (known gap, listed under "does not guarantee" in trust-boundary.md).
  scope "/api/v1/social", AuthWeb do
    pipe_through [:api, :authenticated]

    post "/friends/check", SocialController, :check_friends
  end

  # x0034: world → auth visibility S2S
  scope "/internal/v1", AuthWeb do
    pipe_through [:api, :internal]

    get "/access", AccessController, :show
  end

  scope "/", AuthWeb do
    get "/health", HealthController, :index
    get "/ready", HealthController, :ready
    get "/.well-known/jwks.json", JwksController, :index
  end

  # Enable LiveDashboard and Swoosh mailbox preview in development
  if Application.compile_env(:auth, :dev_routes) do
    # If you want to use the LiveDashboard in production, you should put
    # it behind authentication and allow only admins to access it.
    # If your application does not have an admins-only section yet,
    # you can use Plug.BasicAuth to set up some basic authentication
    # as long as you are also using SSL (which you should anyway).
    import Phoenix.LiveDashboard.Router

    scope "/dev" do
      pipe_through [:fetch_session, :protect_from_forgery]

      live_dashboard "/dashboard", metrics: AuthWeb.Telemetry
      forward "/mailbox", Plug.Swoosh.MailboxPreview
    end
  end
end
