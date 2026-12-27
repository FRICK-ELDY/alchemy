defmodule World.FederationTest do
  use World.DataCase, async: false

  import ExUnit.CaptureLog

  alias World.Federation
  alias World.Federation.Endpoint
  alias World.Federation.ExhibitCache
  alias World.Federation.ExhibitExport
  alias World.Federation.Fetcher
  alias World.Federation.Ledger
  alias World.Federation.Peer
  alias World.Rooms

  @op_a "11111111-1111-4111-8111-111111111111"
  @op_b "22222222-2222-4222-8222-222222222222"

  setup do
    prev_op = Application.get_env(:world, :operator)
    prev_local = Application.get_env(:world, :federation_allow_insecure_local_endpoints)
    prev_entry = Application.get_env(:world, :federation_public_entry_endpoint)

    ExhibitCache.clear_all()

    Application.put_env(:world, :operator, %{
      operator_id: @op_b,
      display_name: "Mori Town",
      handle_domain: "mori.example"
    })

    Application.put_env(:world, :federation_allow_insecure_local_endpoints, false)
    Application.put_env(:world, :federation_public_entry_endpoint, nil)

    on_exit(fn ->
      ExhibitCache.clear_all()
      Application.put_env(:world, :operator, prev_op)
      Application.put_env(:world, :federation_allow_insecure_local_endpoints, prev_local)
      Application.put_env(:world, :federation_public_entry_endpoint, prev_entry)
    end)

    :ok
  end

  describe "Endpoint validation" do
    test "accepts public https endpoints and rejects http, IP literals, private/reserved TLDs, and userinfo" do
      assert {:ok, "https://mori.example"} = Endpoint.validate_url("https://mori.example/")

      assert {:ok, "https://world.mori.example/api/v1/federation/export/exhibits"} =
               Endpoint.validate_url(
                 "https://world.mori.example/api/v1/federation/export/exhibits",
                 allow_path: true
               )

      assert {:error, :invalid_endpoint} = Endpoint.validate_url("http://mori.example")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://127.0.0.1")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://192.168.1.10")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://mori.local")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://mori.internal")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://user:pass@mori.example")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://mori.example?x=1")
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("https://mori.example#frag")

      assert {:error, :invalid_endpoint} =
               Endpoint.validate_url("https://mori.example/a/../b", allow_path: true)
    end

    test "allows local http endpoints only when explicitly enabled for lab/dev" do
      assert {:error, :invalid_endpoint} = Endpoint.validate_url("http://127.0.0.1:4303")

      assert {:ok, "http://127.0.0.1:4303"} =
               Endpoint.validate_url("http://127.0.0.1:4303", allow_insecure_local: true)

      # Public hosts still must not use http even when local http is enabled.
      assert {:error, :invalid_endpoint} =
               Endpoint.validate_url("http://mori.example", allow_insecure_local: true)
    end
  end

  describe "Ledger defaults, inspect redaction, and unilateral stop" do
    test "flags default to false and tokens are redacted from inspect" do
      {:ok, peer} =
        Federation.upsert_peer(%{
          operator_id: @op_b,
          display_name: "Mori Town",
          exhibit_endpoint: "https://world.mori.example/api/v1/federation/export/exhibits",
          entry_endpoint: "https://mori.example",
          outbound_token: "super-secret-outbound-token",
          inbound_token: "super-secret-inbound-token"
        })

      assert peer.receive_exhibits == false
      assert peer.publish_exhibits == false
      assert peer.suspended == false
      assert peer.inbound_token_hash == Peer.hash_token("super-secret-inbound-token")

      inspected = inspect(peer)
      refute String.contains?(inspected, "super-secret-outbound-token")
      refute String.contains?(inspected, "super-secret-inbound-token")
      refute String.contains?(inspected, peer.inbound_token_hash)
    end

    test "valid changeset inspect redacts the outbound token and inbound token hash" do
      outbound = "changeset-secret-outbound"
      inbound = "changeset-secret-inbound"

      changeset =
        Peer.changeset(%Peer{}, peer_attrs(%{outbound_token: outbound, inbound_token: inbound}))

      assert changeset.valid?
      assert changeset.changes.outbound_token == outbound
      assert changeset.changes.inbound_token_hash == Peer.hash_token(inbound)

      inspected = inspect(changeset)
      # The fields stay visible as redacted changes, so the check is not vacuous.
      assert inspected =~ "outbound_token:"
      assert inspected =~ "inbound_token_hash:"
      refute inspected =~ outbound
      refute inspected =~ inbound
      refute inspected =~ Peer.hash_token(inbound)
    end

    test "invalid changeset inspect redacts tokens, including an over-long outbound token" do
      inbound = "changeset-secret-inbound"
      hash = Peer.hash_token(inbound)

      for {outbound, overrides, error_field} <- [
            {"changeset-secret-outbound", %{exhibit_endpoint: "http://mori.example"},
             :exhibit_endpoint},
            {"changeset-secret-outbound" <> String.duplicate("x", 512), %{}, :outbound_token}
          ] do
        attrs = Map.merge(%{outbound_token: outbound, inbound_token: inbound}, overrides)
        changeset = Peer.changeset(%Peer{}, peer_attrs(attrs))

        refute changeset.valid?
        assert Keyword.has_key?(changeset.errors, error_field)
        assert changeset.changes.outbound_token == outbound
        assert changeset.changes.inbound_token_hash == hash

        inspected = inspect(changeset)
        assert inspected =~ "outbound_token:"
        assert inspected =~ "inbound_token_hash:"
        refute inspected =~ "changeset-secret"
        refute inspected =~ hash

        message =
          Exception.message(%Ecto.InvalidChangesetError{action: :insert, changeset: changeset})

        refute message =~ "changeset-secret"
        refute message =~ hash
      end
    end

    test "ledger writes never expose tokens in SQL debug logs" do
      previous = Logger.level()
      Logger.configure(level: :debug)
      on_exit(fn -> Logger.configure(level: previous) end)

      attrs = %{
        operator_id: @op_b,
        display_name: "Mori Town",
        exhibit_endpoint: "https://world.mori.example/api/v1/federation/export/exhibits",
        entry_endpoint: "https://mori.example",
        outbound_token: "log-secret-outbound-1",
        inbound_token: "log-secret-inbound-1"
      }

      log =
        capture_log([level: :debug], fn ->
          assert {:ok, _} = Federation.upsert_peer(attrs)

          assert {:ok, _} =
                   Federation.upsert_peer(%{
                     attrs
                     | outbound_token: "log-secret-outbound-2",
                       inbound_token: "log-secret-inbound-2"
                   })

          assert {:ok, _} = Federation.suspend_peer(@op_b)
        end)

      # Reads are still logged, which proves SQL debug logging was active during the capture.
      assert log =~ "federation_peers"
      refute log =~ "log-secret"
      refute log =~ Peer.hash_token("log-secret-inbound-1")
      refute log =~ Peer.hash_token("log-secret-inbound-2")
    end

    test "A-side suspend or receive_exhibits=false immediately purges cached exhibits" do
      {:ok, peer} =
        Federation.upsert_peer(%{
          operator_id: @op_b,
          display_name: "Mori Town",
          exhibit_endpoint: "https://world.mori.example/api/v1/federation/export/exhibits",
          entry_endpoint: "https://mori.example",
          receive_exhibits: true,
          outbound_token: "tok-b"
        })

      now = DateTime.utc_now() |> DateTime.truncate(:second)
      exp = DateTime.add(now, 180, :second)

      ExhibitCache.put_exhibits(
        peer.operator_id,
        [
          %{
            operator_id: @op_b,
            operator_name: "Mori Town",
            exhibit_id: "lamp-01",
            title: "Lamp Studio",
            entry_endpoint: "https://mori.example",
            content_rating: "all_ages",
            updated_at: DateTime.to_iso8601(now),
            expires_at: DateTime.to_iso8601(exp)
          }
        ],
        now,
        exp
      )

      assert length(Federation.list_active_exhibits(now)) == 1

      # Unilateral suspend immediately hides it.
      {:ok, _} = Federation.suspend_peer(@op_b)
      assert Federation.list_active_exhibits(now) == []
      assert ExhibitCache.get_entry(@op_b) == :miss

      # Resuming does not resurrect purged cache, and receive_exhibits=false also purges.
      {:ok, _} = Federation.resume_peer(@op_b)

      ExhibitCache.put_exhibits(
        peer.operator_id,
        [
          %{
            operator_id: @op_b,
            operator_name: "Mori Town",
            exhibit_id: "lamp-01",
            title: "Lamp Studio",
            entry_endpoint: "https://mori.example",
            content_rating: "all_ages",
            updated_at: DateTime.to_iso8601(now),
            expires_at: DateTime.to_iso8601(exp)
          }
        ],
        now,
        exp
      )

      assert length(Federation.list_active_exhibits(now)) == 1
      {:ok, _} = Federation.set_flags(@op_b, %{receive_exhibits: false})
      assert Federation.list_active_exhibits(now) == []
    end
  end

  describe "an operator stop survives re-registration (s-1186)" do
    test "upsert_peer updates tokens without changing omitted flags of a suspended peer" do
      {:ok, _} =
        upsert_receivable_peer(%{
          publish_exhibits: true,
          allow_external_assets: true,
          outbound_token: "tok-old"
        })

      {:ok, _} = Federation.suspend_peer(@op_b)

      assert {:ok, _} = Federation.upsert_peer(peer_attrs(%{outbound_token: "tok-new"}))

      assert {:ok,
              %Peer{
                suspended: true,
                receive_exhibits: true,
                publish_exhibits: true,
                allow_external_assets: true,
                outbound_token: "tok-new"
              }} = Federation.get_peer(@op_b)
    end

    test "upsert_peer refuses to clear suspended and leaves the ledger untouched" do
      {:ok, _} = upsert_receivable_peer(%{outbound_token: "tok-old"})
      {:ok, stopped} = Federation.suspend_peer(@op_b)

      for value <- [false, "false"] do
        assert {:error, changeset} =
                 Federation.upsert_peer(
                   peer_attrs(%{suspended: value, outbound_token: "tok-new"})
                 )

        assert {_message, meta} = changeset.errors[:suspended]
        assert meta[:reason] == :resume_required
        assert Federation.get_peer(@op_b) == {:ok, stopped}
      end

      assert {:ok, %Peer{suspended: false}} = Federation.resume_peer(@op_b)
      assert {:ok, _} = Federation.upsert_peer(peer_attrs(%{suspended: false}))
    end
  end

  describe "startup seed config (s-1186)" do
    setup do
      previous = Application.get_env(:world, :federation_seed_peers)

      on_exit(fn ->
        if previous,
          do: Application.put_env(:world, :federation_seed_peers, previous),
          else: Application.delete_env(:world, :federation_seed_peers)
      end)
    end

    test "a new peer takes the configured flags without a warning" do
      log = seed(%{"receive_exhibits" => true, "suspended" => false})

      assert {:ok,
              %Peer{
                receive_exhibits: true,
                publish_exhibits: false,
                allow_external_assets: false,
                suspended: false
              }} = Federation.get_peer(@op_b)

      refute log =~ "world.federation:"
    end

    test "loosening flags are ignored with a warning while other fields are updated" do
      {:ok, _} = Federation.upsert_peer(peer_attrs(%{outbound_token: "tok-old"}))
      {:ok, _} = Federation.suspend_peer(@op_b)

      log =
        seed(%{
          "display_name" => "Mori Town 2",
          "outbound_token" => "tok-new",
          "suspended" => false,
          "receive_exhibits" => true,
          "publish_exhibits" => true,
          "allow_external_assets" => true
        })

      assert {:ok,
              %Peer{
                display_name: "Mori Town 2",
                outbound_token: "tok-new",
                suspended: true,
                receive_exhibits: false,
                publish_exhibits: false,
                allow_external_assets: false
              }} = Federation.get_peer(@op_b)

      assert log =~ "[warning]"

      assert log =~
               "ignored seed config that would loosen flags: operator_id=#{@op_b} " <>
                 "flags=suspended,receive_exhibits,publish_exhibits,allow_external_assets"

      refute log =~ "tok-new"
    end

    test "stopping flags are applied to an existing peer and logged once" do
      {:ok, _} = upsert_receivable_peer(%{publish_exhibits: true, allow_external_assets: true})

      config = %{
        "suspended" => true,
        "receive_exhibits" => false,
        "allow_external_assets" => false
      }

      assert seed(config) =~
               "seed config stopped flags: operator_id=#{@op_b} " <>
                 "flags=suspended,receive_exhibits,allow_external_assets"

      assert {:ok,
              %Peer{
                suspended: true,
                receive_exhibits: false,
                publish_exhibits: true,
                allow_external_assets: false
              }} = Federation.get_peer(@op_b)

      refute seed(config) =~ "world.federation:"
    end

    test "an invalid entry is skipped but still stops an existing peer" do
      {:ok, _} = upsert_receivable_peer(%{outbound_token: "tok-old"})

      log =
        seed(%{
          "entry_endpoint" => "http://127.0.0.1",
          "display_name" => "Not applied",
          "outbound_token" => "tok-new",
          "suspended" => true,
          "publish_exhibits" => true
        })

      assert log =~ "skipping invalid seed peer: operator_id=\"#{@op_b}\""
      assert log =~ "seed config stopped flags: operator_id=#{@op_b} flags=suspended"
      refute log =~ "tok-new"

      assert {:ok,
              %Peer{
                suspended: true,
                publish_exhibits: false,
                display_name: "Mori Town",
                entry_endpoint: "https://mori.example",
                outbound_token: "tok-old"
              }} = Federation.get_peer(@op_b)
    end

    test "a null flag is rejected for a new peer and never loosens an existing one" do
      assert seed(%{"receive_exhibits" => nil}) =~ "skipping invalid seed peer"
      assert {:error, :not_found} = Federation.get_peer(@op_b)

      {:ok, _} = upsert_receivable_peer(%{})
      {:ok, _} = Federation.suspend_peer(@op_b)

      assert seed(%{"suspended" => nil}) =~ "skipping invalid seed peer"
      assert {:error, _} = Federation.upsert_peer(peer_attrs(%{suspended: nil}))
      assert {:ok, %Peer{suspended: true}} = Federation.get_peer(@op_b)
    end

    test "an entry that is not an object is skipped without affecting later entries" do
      {:ok, _} = upsert_receivable_peer(%{})

      attrs = peer_attrs(%{suspended: true})
      Application.put_env(:world, :federation_seed_peers, ["stray-secret", attrs])
      log = capture_log(fn -> assert :ok = Ledger.seed_from_config!() end)

      assert log =~ "skipping invalid seed peer: not an object"
      refute log =~ "stray-secret"
      assert {:ok, %Peer{suspended: true}} = Federation.get_peer(@op_b)
    end

    defp seed(overrides) do
      attrs = Map.new(peer_attrs(%{}), fn {key, value} -> {Atom.to_string(key), value} end)
      Application.put_env(:world, :federation_seed_peers, [Map.merge(attrs, overrides)])
      capture_log(fn -> assert :ok = Ledger.seed_from_config!() end)
    end
  end

  describe "B-side ExhibitExport filtering and minimal JSON contract" do
    test "exports strictly public + all_ages + consented rooms with exactly 8 fields" do
      {:ok, r_ok, _, _} =
        Rooms.create("exhibit-ok", "owner-b", "public", "all_ages",
          display_name: "Lamp\tStudio\u202E",
          description: "secret long description not exported"
        )

      {:ok, true} = Rooms.set_allow_federated_exhibit(r_ok, "owner-b", true)

      # Non-consented public all_ages -> excluded
      {:ok, _r_no_consent, _, _} =
        Rooms.create("exhibit-no-consent", "owner-b", "public", "all_ages")

      # Private + consented -> excluded fail-closed
      {:ok, r_priv, _, _} = Rooms.create("exhibit-private", "owner-b", "private", "all_ages")
      {:ok, true} = Rooms.set_allow_federated_exhibit(r_priv, "owner-b", true)

      # Friends + consented -> excluded fail-closed
      {:ok, r_friends, _, _} = Rooms.create("exhibit-friends", "owner-b", "friends", "all_ages")
      {:ok, true} = Rooms.set_allow_federated_exhibit(r_friends, "owner-b", true)

      # Adult-rated public + consented -> excluded fail-closed
      {:ok, r_adult, _, _} = Rooms.create("exhibit-adult", "owner-b", "public", "adult_social")
      {:ok, true} = Rooms.set_allow_federated_exhibit(r_adult, "owner-b", true)

      {:ok, payload} = ExhibitExport.build_export_payload()

      assert payload.schema == ExhibitExport.schema_version()
      assert payload.operator_id == @op_b
      assert payload.operator_name == "Mori Town"
      assert length(payload.exhibits) == 1

      [ex] = payload.exhibits
      assert ex.exhibit_id == "exhibit-ok"
      assert ex.title == "Lamp Studio"
      assert ex.entry_endpoint == "https://mori.example"
      assert ex.content_rating == "all_ages"
      assert ex.operator_id == @op_b
      assert ex.operator_name == "Mori Town"

      assert Map.keys(ex) |> Enum.sort() == [
               :content_rating,
               :entry_endpoint,
               :exhibit_id,
               :expires_at,
               :operator_id,
               :operator_name,
               :title,
               :updated_at
             ]

      # B-side consent revocation removes it from export immediately.
      {:ok, false} = Rooms.set_allow_federated_exhibit(r_ok, "owner-b", false)
      {:ok, payload_after} = ExhibitExport.build_export_payload()
      assert payload_after.exhibits == []
    end
  end

  describe "A-side Fetcher fail-closed validation" do
    setup do
      {:ok, peer} =
        Federation.upsert_peer(%{
          operator_id: @op_b,
          display_name: "Mori Town",
          exhibit_endpoint: "https://world.mori.example/api/v1/federation/export/exhibits",
          entry_endpoint: "https://mori.example",
          receive_exhibits: true,
          outbound_token: "fed-secret-token"
        })

      %{peer: peer}
    end

    test "accepts valid payload and stores in independent cache without touching rooms table", %{
      peer: peer
    } do
      now = ~U[2026-12-25 12:00:00Z]
      exp = ~U[2026-12-25 12:04:00Z]

      body = valid_payload_json(@op_b, "https://mori.example", now, exp, 1)

      http_fun = fn url, headers, _opts ->
        assert url == peer.exhibit_endpoint
        assert {"x-alchemy-federation-operator-id", @op_a} in headers
        assert {"x-alchemy-federation-token", "fed-secret-token"} in headers

        refute Enum.any?(headers, fn {k, _} ->
                 k in ["authorization", "x-alchemy-internal-token"]
               end)

        {:ok, %{status: 200, body: body}}
      end

      assert {:ok, [ex]} =
               Fetcher.fetch_peer(peer, now: now, http_fun: http_fun, self_operator_id: @op_a)

      assert ex.exhibit_id == "room-1"
      assert length(Federation.list_active_exhibits(now)) == 1
      # Independent cache: rooms table must remain empty.
      assert World.Repo.all(World.Rooms.Room) == []

      # After TTL expires, cache returns empty automatically.
      after_exp = DateTime.add(exp, 1, :second)
      assert Federation.list_active_exhibits(after_exp) == []
    end

    test "rejects >64 KiB body, >20 exhibits, mismatched origin, redirect, timeout, and >5m TTL",
         %{
           peer: peer
         } do
      now = ~U[2026-12-25 12:00:00Z]
      exp_ok = ~U[2026-12-25 12:04:00Z]

      # 1. > 64 KiB
      huge = String.duplicate("a", Fetcher.max_body_bytes() + 1)

      assert {:error, :body_too_large} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 200, body: huge}} end
               )

      # 2. > 20 exhibits
      body_21 = valid_payload_json(@op_b, "https://mori.example", now, exp_ok, 21)

      assert {:error, :too_many_exhibits} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 200, body: body_21}} end
               )

      # 3. Mismatched entry_endpoint origin
      body_bad_origin = valid_payload_json(@op_b, "https://evil.example", now, exp_ok, 1)

      assert {:error, :entry_endpoint_origin_mismatch} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 200, body: body_bad_origin}} end
               )

      # 4. 3xx redirect
      assert {:error, :redirect_rejected} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 302, body: ""}} end
               )

      # 5. Timeout / transport error
      assert {:error, {:transport_error, :timeout}} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:error, :timeout} end
               )

      # 6. TTL > 5 minutes (301 seconds)
      exp_too_long = DateTime.add(now, 301, :second)
      body_long_ttl = valid_payload_json(@op_b, "https://mori.example", now, exp_too_long, 1)

      assert {:error, :ttl_exceeded} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 200, body: body_long_ttl}} end
               )

      # 7. Already expired
      exp_past = DateTime.add(now, -1, :second)
      body_expired = valid_payload_json(@op_b, "https://mori.example", now, exp_past, 1)

      assert {:error, :exhibit_expired} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 200, body: body_expired}} end
               )

      assert Federation.list_active_exhibits(now) == []
    end

    test "403 from B (publish_exhibits=false) immediately purges A-side cache", %{peer: peer} do
      now = ~U[2026-12-25 12:00:00Z]
      exp = ~U[2026-12-25 12:04:00Z]
      body = valid_payload_json(@op_b, "https://mori.example", now, exp, 1)

      assert {:ok, [_]} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ -> {:ok, %{status: 200, body: body}} end
               )

      assert length(Federation.list_active_exhibits(now)) == 1

      assert {:error, {:remote_revoked, 403}} =
               Fetcher.fetch_peer(peer,
                 now: now,
                 self_operator_id: @op_a,
                 http_fun: fn _, _, _ ->
                   {:ok, %{status: 403, body: ~s({"error":"federation_publish_disabled"})}}
                 end
               )

      assert Federation.list_active_exhibits(now) == []
    end

    test "upsert_peer accepts string-keyed JSON attrs with inbound_token without mixed-key crash" do
      op_id = Ecto.UUID.generate()

      assert {:ok, peer} =
               Federation.upsert_peer(%{
                 "operator_id" => op_id,
                 "display_name" => "Seeded Peer",
                 "exhibit_endpoint" => "https://seed.example/api/v1/federation/export/exhibits",
                 "entry_endpoint" => "https://seed.example",
                 "inbound_token" => "string-keyed-secret-token-32bytes!",
                 "publish_exhibits" => true
               })

      assert is_binary(peer.inbound_token_hash) and byte_size(peer.inbound_token_hash) == 64

      assert {:ok, _} =
               Federation.authenticate_inbound_peer(op_id, "string-keyed-secret-token-32bytes!")
    end

    test "fetcher rejects duplicate exhibit_id and honors tighter envelope expires_at" do
      op_id = Ecto.UUID.generate()
      now = ~U[2026-12-25 00:00:00Z]
      tight_env_exp = DateTime.add(now, 30, :second)
      item_exp = DateTime.add(now, 180, :second)

      {:ok, peer} =
        Federation.upsert_peer(%{
          operator_id: op_id,
          display_name: "Mori Town",
          exhibit_endpoint: "https://mori.example/api/v1/federation/export/exhibits",
          entry_endpoint: "https://mori.example",
          receive_exhibits: true,
          outbound_token: "token-dup-check-secret-1234567890"
        })

      dup_body =
        Jason.encode!(%{
          "schema" => ExhibitExport.schema_version(),
          "operator_id" => op_id,
          "operator_name" => "Mori Town",
          "issued_at" => DateTime.to_iso8601(now),
          "expires_at" => DateTime.to_iso8601(item_exp),
          "exhibits" => [
            %{
              "operator_id" => op_id,
              "operator_name" => "Mori Town",
              "exhibit_id" => "dup-1",
              "title" => "A",
              "entry_endpoint" => "https://mori.example",
              "content_rating" => "all_ages",
              "updated_at" => DateTime.to_iso8601(now),
              "expires_at" => DateTime.to_iso8601(item_exp)
            },
            %{
              "operator_id" => op_id,
              "operator_name" => "Mori Town",
              "exhibit_id" => "dup-1",
              "title" => "B",
              "entry_endpoint" => "https://mori.example",
              "content_rating" => "all_ages",
              "updated_at" => DateTime.to_iso8601(now),
              "expires_at" => DateTime.to_iso8601(item_exp)
            }
          ]
        })

      assert {:error, :duplicate_exhibit_id} =
               Fetcher.validate_and_parse_response(dup_body, peer, now)

      tight_body =
        Jason.encode!(%{
          "schema" => ExhibitExport.schema_version(),
          "operator_id" => op_id,
          "operator_name" => "Mori Town",
          "issued_at" => DateTime.to_iso8601(now),
          "expires_at" => DateTime.to_iso8601(tight_env_exp),
          "exhibits" => [
            %{
              "operator_id" => op_id,
              "operator_name" => "Mori Town",
              "exhibit_id" => "room-tight",
              "title" => "Tight TTL",
              "entry_endpoint" => "https://mori.example",
              "content_rating" => "all_ages",
              "updated_at" => DateTime.to_iso8601(now),
              "expires_at" => DateTime.to_iso8601(item_exp)
            }
          ]
        })

      assert {:ok, [_], ^tight_env_exp} =
               Fetcher.validate_and_parse_response(tight_body, peer, now)
    end
  end

  describe "A-side Fetcher poll cycle" do
    test "a newly registered peer is fetched on the first cycle" do
      {:ok, _peer} = upsert_receivable_peer(%{outbound_token: "fed-secret-token"})

      now = DateTime.utc_now() |> DateTime.truncate(:second)
      body = valid_payload_json(@op_b, "https://mori.example", now, DateTime.add(now, 120), 1)
      test_pid = self()

      http_fun = fn url, _headers, _opts ->
        send(test_pid, {:fetched, url})
        {:ok, %{status: 200, body: body}}
      end

      assert :ok = Federation.fetch_all_now(http_fun: http_fun, self_operator_id: @op_a)

      assert_received {:fetched, "https://world.mori.example/api/v1/federation/export/exhibits"}
      assert [%{exhibit_id: "room-1"}] = Federation.list_active_exhibits()
    end

    test "the periodic :poll attempts a new peer and then honors its backoff" do
      # No outbound token: the attempt fails before any HTTP request is made.
      {:ok, _peer} = upsert_receivable_peer(%{})

      {first, _log} = poll(poll_state())
      assert %{@op_b => %{failures: 1, next_due_ms: next_due_ms}} = first.backoff
      assert next_due_ms > System.monotonic_time(:millisecond)

      assert {second, ""} = poll(first)
      assert second.backoff == first.backoff
    end
  end

  describe "A-side fetch failure logs and retry after a ledger change (s-1187)" do
    @token "dummy-outbound-secret"

    setup do
      previous = Logger.level()
      Logger.configure(level: :info)
      on_exit(fn -> Logger.configure(level: previous) end)

      {:ok, _} = upsert_receivable_peer(%{outbound_token: @token})
      # `updated_at` has second precision, so the row must predate the attempts under test.
      backdate_peer()
      :ok
    end

    test "each kind of failure is logged once with its reason and without secrets" do
      # The error Mint returns for a malformed header carries the header value.
      leaky = %Req.HTTPError{
        protocol: :http1,
        reason: {:invalid_header_value, "x-alchemy-federation-token", @token}
      }

      tls = %Req.TransportError{reason: {:tls_alert, {:unknown_ca, ~c"#{@token}"}}}

      for {response, reason} <- [
            {{:ok, %{status: 401, body: @token}}, "remote_revoked:401"},
            {{:ok, %{status: 403, body: @token}}, "remote_revoked:403"},
            {{:ok, %{status: 503, body: @token}}, "http_status:503"},
            {{:ok, %{status: 302, body: @token}}, "redirect_rejected"},
            {{:ok, %{status: 200, body: @token}}, "invalid_json"},
            {{:error, :body_too_large}, "body_too_large"},
            {{:error, %Req.TransportError{reason: :econnrefused}},
             "transport_error:econnrefused"},
            {{:error, tls}, "transport_error:tls_alert:unknown_ca"},
            {{:error, leaky}, "transport_error:invalid_header_value"},
            {{:error, @token}, "transport_error:other"}
          ] do
        {_state, log} = poll(poll_state(response))
        assert_failure_log(log, reason, 1, 60)
      end
    end

    test "the real HTTP transport reports the status of an oversized error page" do
      oversized = String.duplicate("a", Fetcher.max_body_bytes() + 1)
      plug = fn conn, _opts -> Plug.Conn.send_resp(conn, status_from_path(conn), oversized) end
      options = [plug: plug, ip: {127, 0, 0, 1}, port: 0, startup_log: false]
      server = start_supervised!({Bandit, options})
      {:ok, {_ip, port}} = ThousandIsland.listener_info(server)
      Application.put_env(:world, :federation_allow_insecure_local_endpoints, true)

      for {status, reason} <- [
            {403, "remote_revoked:403"},
            {503, "http_status:503"},
            {200, "body_too_large"}
          ] do
        log = poll_real_transport("http://127.0.0.1:#{port}/#{status}", @token)
        assert_failure_log(log, reason, 1, 60)
      end

      log = poll_real_transport("http://127.0.0.1:#{port}/200", "#{@token}\nbroken")
      assert_failure_log(log, "transport_error:invalid_header_value", 1, 60)
    end

    test "a missing outbound token and an unconfigured operator ID are logged" do
      {_state, log} = poll(poll_state(ok_response(), self_operator_id: nil))
      assert_failure_log(log, "self_operator_unconfigured", 1, 60)

      {:ok, _} = Federation.upsert_peer(peer_attrs(%{outbound_token: nil}))
      {_state, log} = poll(poll_state())
      assert_failure_log(log, "missing_outbound_token", 1, 60)
    end

    test "logs while the delay grows, then only a reason change and the recovery" do
      state =
        for {failures, delay_s} <- [{1, 60}, {2, 120}, {3, 240}, {4, 480}, {5, 600}],
            reduce: poll_state(http_error(503)) do
          state ->
            {state, log} = poll(expire(state))
            assert_failure_log(log, "http_status:503", failures, delay_s)
            state
        end

      assert {state, ""} = poll(expire(state))
      assert state.backoff[@op_b].failures == 6

      {state, log} = poll(state |> expire() |> respond(http_error(500)))
      assert_failure_log(log, "http_status:500", 7, 600)

      {state, log} = poll(state |> expire() |> respond(ok_response()))
      assert log =~ "[info]"
      assert log =~ "recovered: operator_id=#{@op_b} previous_reason=http_status:500 failures=7"
      refute log =~ @token
      assert state.backoff == %{}

      assert {_state, ""} = poll(state)
    end

    test "the logged delay is rounded up to the polling interval" do
      # `handle_info/2` schedules the next poll in this process, long after the test ends.
      {state, log} = poll(%{poll_state(http_error(503)) | interval_ms: 1_200_000})
      Process.cancel_timer(state.timer_ref)
      assert_failure_log(log, "http_status:503", 1, 1200)

      {state, log} = poll(%{poll_state(http_error(503)) | interval_ms: 45_000})
      Process.cancel_timer(state.timer_ref)
      assert_failure_log(log, "http_status:503", 1, 90)
    end

    test "a waiting peer is fetched on the next poll only after its ledger row changed" do
      {failed, _log} = poll(poll_state(http_error(503)))
      waiting = respond(failed, ok_response())

      assert {^waiting, ""} = poll(waiting)

      # Same values, newer `updated_at`.
      {:ok, _} = Federation.suspend_peer(@op_b)
      assert {^waiting, ""} = poll(waiting)
      {:ok, _} = Federation.resume_peer(@op_b)
      {state, log} = poll(waiting)
      assert log =~ "recovered: operator_id=#{@op_b}"
      assert state.backoff == %{}
    end

    test "a value changed within the same second as the attempt is detected" do
      {failed, _log} = poll(poll_state(http_error(503)))
      {:ok, before} = Federation.get_peer(@op_b)

      {:ok, _} = Federation.upsert_peer(peer_attrs(%{outbound_token: "tok-new"}))
      set_updated_at(before.updated_at)

      {state, log} = poll(respond(failed, ok_response()))
      assert log =~ "recovered: operator_id=#{@op_b}"
      assert state.backoff == %{}
    end

    test "after a ledger change the same failure is logged as a new start" do
      capped =
        for _ <- 1..6, reduce: poll_state(http_error(503)) do
          state -> state |> expire() |> poll() |> elem(0)
        end

      assert {_state, ""} = poll(expire(capped))

      {:ok, _} = Federation.upsert_peer(peer_attrs(%{display_name: "Mori Town 2"}))
      {_state, log} = poll(capped)
      assert_failure_log(log, "http_status:503", 1, 60)
    end

    test "a deleted peer leaves no retry state" do
      {failed, _log} = poll(poll_state(http_error(503)))
      assert Map.has_key?(failed.backoff, @op_b)

      :ok = Federation.delete_peer(@op_b)
      assert {%{backoff: backoff}, ""} = poll(failed)
      assert backoff == %{}
    end

    test "fetch_all_now ignores the wait and restarts the failure count" do
      {failed, _log} = poll(poll_state(http_error(503)))
      opts = failed.fetch_opts

      {failed_again, log} =
        with_log(fn ->
          {:reply, :ok, state} = Fetcher.handle_call({:fetch_all_now, opts}, nil, failed)
          state
        end)

      assert_failure_log(log, "http_status:503", 1, 60)
      assert %{@op_b => %{failures: 1}} = failed_again.backoff
    end

    test "the retry state never holds the token" do
      {state, _log} = poll(poll_state(http_error(503)))
      refute inspect(state.backoff, limit: :infinity, printable_limit: :infinity) =~ @token
    end

    defp assert_failure_log(log, reason, failures, delay_s) do
      assert log =~ "[warning]"

      assert log =~
               "exhibit fetch failed: operator_id=#{@op_b} reason=#{reason} " <>
                 "failures=#{failures} next_attempt_in_s=#{delay_s}"

      assert length(String.split(log, "world.federation")) == 2
      refute log =~ @token
    end

    defp status_from_path(%Plug.Conn{path_info: [status]}), do: String.to_integer(status)

    defp poll_real_transport(url, token) do
      {:ok, _} =
        Federation.upsert_peer(peer_attrs(%{exhibit_endpoint: url, outbound_token: token}))

      state = poll_state()
      {_state, log} = poll(%{state | fetch_opts: Keyword.delete(state.fetch_opts, :http_fun)})
      log
    end

    defp http_error(status), do: {:ok, %{status: status, body: ""}}

    defp ok_response do
      now = DateTime.utc_now() |> DateTime.truncate(:second)
      body = valid_payload_json(@op_b, "https://mori.example", now, DateTime.add(now, 120), 1)
      {:ok, %{status: 200, body: body}}
    end

    defp respond(state, response) do
      put_in(state.fetch_opts[:http_fun], fn _url, _headers, _opts -> response end)
    end

    # Ends the current wait without sleeping.
    defp expire(state) do
      due_ms = System.monotonic_time(:millisecond)
      backoff = Map.new(state.backoff, fn {id, e} -> {id, %{e | next_due_ms: due_ms}} end)
      %{state | backoff: backoff}
    end

    defp backdate_peer do
      set_updated_at(DateTime.utc_now() |> DateTime.add(-3600) |> DateTime.truncate(:second))
    end

    defp set_updated_at(updated_at) do
      {1, _} = World.Repo.update_all(Peer, set: [updated_at: updated_at])
    end
  end

  # State for calling `handle_info/2` directly; an interval of 0 schedules no further polls.
  defp poll_state(response \\ {:error, :unused}, opts \\ []) do
    http_fun = fn _url, _headers, _opts -> response end
    fetch_opts = Keyword.merge([http_fun: http_fun, self_operator_id: @op_a], opts)
    %{interval_ms: 0, backoff: %{}, timer_ref: nil, fetch_opts: fetch_opts}
  end

  defp poll(state) do
    with_log(fn ->
      {:noreply, state} = Fetcher.handle_info(:poll, state)
      state
    end)
  end

  defp upsert_receivable_peer(extra) do
    Federation.upsert_peer(peer_attrs(Map.merge(%{receive_exhibits: true}, extra)))
  end

  defp peer_attrs(extra) do
    Map.merge(
      %{
        operator_id: @op_b,
        display_name: "Mori Town",
        exhibit_endpoint: "https://world.mori.example/api/v1/federation/export/exhibits",
        entry_endpoint: "https://mori.example"
      },
      extra
    )
  end

  defp valid_payload_json(op_id, entry_endpoint, now, exp, count) do
    exhibits =
      for i <- 1..count do
        %{
          "operator_id" => op_id,
          "operator_name" => "Mori Town",
          "exhibit_id" => "room-#{i}",
          "title" => "Exhibit #{i}",
          "entry_endpoint" => entry_endpoint,
          "content_rating" => "all_ages",
          "updated_at" => DateTime.to_iso8601(now),
          "expires_at" => DateTime.to_iso8601(exp)
        }
      end

    Jason.encode!(%{
      "schema" => ExhibitExport.schema_version(),
      "operator_id" => op_id,
      "operator_name" => "Mori Town",
      "issued_at" => DateTime.to_iso8601(now),
      "expires_at" => DateTime.to_iso8601(exp),
      "exhibits" => exhibits
    })
  end
end
