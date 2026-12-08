# Debug seed accounts for local development.
#
# Run manually with:
#
#     mix run priv/repo/seeds.exs
#
# Also runs automatically on `docker compose up` (after migrations).
# Idempotent: existing accounts are skipped, so re-running is safe.
# Dev/test convenience only — never wire this into a production release.

if Mix.env() == :prod do
  IO.puts("seeds: skipped (prod environment)")
else
  adult_birthday = ~D[2000-01-01]
  # Age 15 at seed time (13..17 → `age_tier: "minor"`). Re-seeding skips existing rows, so a
  # long-lived dev DB ages this account into "adult" after ~3 years; recreate the volume then.
  minor_birthday = Date.shift(Date.utc_today(), year: -15)

  # Named accounts for functional E2E / local login. `minnie` is the minor fixture (x014a / x0154).
  named_users = [
    %{username: "alice", email: "alice@example.com", birthday: adult_birthday},
    %{username: "bob", email: "bob@example.com", birthday: adult_birthday},
    %{username: "carol", email: "carol@example.com", birthday: adult_birthday},
    %{username: "admin", email: "admin@example.com", birthday: adult_birthday},
    %{username: "minnie", email: "minnie@example.com", birthday: minor_birthday}
  ]

  # x0154 Phase 2c: 30 pre-seeded adults for Compose voice load (voice01..voice30).
  # Created at seed time so the load probe never hits /register during measurement.
  load_users =
    for n <- 1..30 do
      id = n |> Integer.to_string() |> String.pad_leading(2, "0")

      %{
        username: "voice#{id}",
        email: "voice#{id}@example.com",
        birthday: adult_birthday
      }
    end

  debug_users = named_users ++ load_users

  # Satisfies password complexity: 8+ chars, 1 digit, 1 lowercase, 1 uppercase.
  password = "Password1"

  for attrs <- debug_users do
    case Auth.Accounts.User.get_by_username(attrs.username) do
      {:ok, _user} ->
        IO.puts("seeds: skip (already exists): #{attrs.username}")

      {:error, _not_found} ->
        case Auth.Accounts.register(%{
               username: attrs.username,
               email: attrs.email,
               password: password,
               birthday: attrs.birthday,
               promo_code: nil,
               tos_agreed: true
             }) do
          {:ok, user} ->
            IO.puts("seeds: created #{user.username} <#{user.email}> (password: #{password})")

          {:error, error} ->
            IO.puts("seeds: FAILED for #{attrs.username}: #{Exception.message(error)}")
        end
    end
  end
end
