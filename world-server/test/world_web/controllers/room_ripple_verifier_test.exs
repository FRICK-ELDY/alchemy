defmodule WorldWeb.RoomRippleVerifierTest do
  use WorldWeb.ConnCase, async: false

  alias World.Audit.ConnectionAuditLog
  alias World.PlaceHashes
  alias World.Rooms
  alias World.TestAuthHelpers
  alias World.TestSpawnTicketHelpers

  defmodule ConfigurableRippleEngine do
    @behaviour World.Verifier.RippleEngine

    @impl true
    def verify_ripple(room_id, kind, context) do
      if pid = Application.get_env(:world, :test_ripple_collector) do
        send(pid, {:ripple_called, room_id, kind, context})
      end

      case Application.get_env(:world, :test_ripple_response, :ok) do
        fun when is_function(fun, 3) -> fun.(room_id, kind, context)
        other -> other
      end
    end
  end

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    %{signer: assets_signer} = TestSpawnTicketHelpers.install_test_assets_jwks!()

    prev_engine = Application.get_env(:world, :ripple_engine)
    prev_resp = Application.get_env(:world, :test_ripple_response)
    prev_collector = Application.get_env(:world, :test_ripple_collector)

    Application.put_env(:world, :ripple_engine, ConfigurableRippleEngine)
    Application.put_env(:world, :test_ripple_response, :ok)
    Application.put_env(:world, :test_ripple_collector, self())

    on_exit(fn ->
      restore_env(:ripple_engine, prev_engine)
      restore_env(:test_ripple_response, prev_resp)
      restore_env(:test_ripple_collector, prev_collector)
    end)

    {:ok, signer: signer, assets_signer: assets_signer}
  end

  defp restore_env(key, nil), do: Application.delete_env(:world, key)
  defp restore_env(key, val), do: Application.put_env(:world, key, val)

  defp set_ripple_response(response) do
    Application.put_env(:world, :test_ripple_response, response)
  end

  defp flush_ripple_calls do
    receive do
      {:ripple_called, _, _, _} -> flush_ripple_calls()
    after
      0 -> :ok
    end
  end

  defp unique_room_id(prefix) do
    "#{prefix}-#{System.unique_integer([:positive])}"
  end

  defp create_room(signer, owner, room_id) do
    assert %{"room_id" => ^room_id} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room_id, visibility: "public"})
             |> json_response(201)

    room_id
  end

  defp issue_room_token(signer, sub, room_id, role) do
    {pub, priv} = TestAuthHelpers.session_keypair()

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post("/api/v1/rooms/#{room_id}/tokens", %{
        role: role,
        session_pub: TestAuthHelpers.session_pub_b64(pub)
      })
      |> json_response(200)

    {body["token"], pub, priv, body}
  end

  defp issue_host_attestation(host_token, host_priv, room_id) do
    {host_pub, _host_priv} = :crypto.generate_key(:eddsa, :ed25519)

    %{"attestation" => attestation} =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        host_priv,
        "/api/v1/rooms/#{room_id}/host_keys",
        %{host_pub: Base.url_encode64(host_pub, padding: false)}
      )
      |> json_response(200)

    attestation
  end

  describe ":save ripple hook" do
    test "enforces :ok, {:reject, :policy} (422 + no DB write/ticket burn), and {:error, :backend_down} (500 + no DB write/ticket burn)",
         %{signer: signer, assets_signer: assets_signer} do
      owner = "owner-save-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-save"))
      {host_token, _pub, host_priv, _} = issue_room_token(signer, owner, room_id, "host")

      scene =
        build_conn()
        |> TestAuthHelpers.get_host(host_token, host_priv, "/api/v1/rooms/#{room_id}/scene")
        |> json_response(200)

      rev0 = scene["revision"]
      {:ok, %{"revision" => canon_rev0}} = Rooms.scene(room_id)
      entity_id = hd(scene["entries"])["entity_id"]
      op_chain = String.duplicate("a", 64)
      blake3 = String.duplicate("d", 64)

      spawn_ticket =
        TestSpawnTicketHelpers.spawn_ticket(assets_signer,
          sub: owner,
          room_id: room_id,
          blake3s: [blake3]
        )

      payload = %{
        expected_revision: rev0,
        op_chain_hash: op_chain,
        spawns: [%{"entity_id" => 900, "blake3" => blake3, "spawn_ticket" => spawn_ticket}],
        fields: [%{"entity_id" => entity_id, "r" => 0.3, "g" => 0.4, "b" => 0.5, "a" => 1.0}]
      }

      # 1. {:reject, :policy} -> 422 and no DB commit
      flush_ripple_calls()
      set_ripple_response({:reject, :policy})

      resp_reject =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/scene/save",
          payload
        )
        |> json_response(422)

      assert resp_reject == %{"error" => "destructive_save_rejected"}
      refute inspect(resp_reject) =~ "policy"
      assert_received {:ripple_called, ^room_id, :save, ctx}
      assert ctx.actor_sub == owner
      assert ctx.owner_sub == owner
      assert ctx.op_chain_hash == op_chain
      assert {:ok, %{"revision" => ^canon_rev0}} = Rooms.scene(room_id)
      assert {:ok, %{state: "dormant", host_lease_expires_at: nil}} = Rooms.get(room_id)

      # 2. {:error, :backend_down} -> 500 and no DB commit
      flush_ripple_calls()
      set_ripple_response({:error, :backend_down})

      resp_err =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/scene/save",
          payload
        )
        |> json_response(500)

      assert resp_err == %{"error" => "ripple_verification_failed"}
      refute inspect(resp_err) =~ "backend_down"
      assert {:ok, %{"revision" => ^canon_rev0}} = Rooms.scene(room_id)
      assert {:ok, %{state: "dormant", host_lease_expires_at: nil}} = Rooms.get(room_id)

      # 3. :ok -> 200 and DB commit
      flush_ripple_calls()
      set_ripple_response(:ok)

      resp_ok =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/scene/save",
          payload
        )
        |> json_response(200)

      assert resp_ok["revision"] > rev0
      expected_next = canon_rev0 + 1
      assert {:ok, %{"revision" => ^expected_next}} = Rooms.scene(room_id)
      assert {:ok, %{state: "active", active_host_sub: ^owner}} = Rooms.get(room_id)
    end

    test "returns 200 without diverging from committed DB state when post-commit lease renewal fails (s-1117)",
         %{signer: signer} do
      owner = "owner-save-lease-#{System.unique_integer([:positive])}"
      other = "other-save-lease-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-save-lease"))
      assert {:ok, [^other]} = Rooms.set_eligible_host_subs(room_id, owner, [other])
      {host_token, _pub, host_priv, _} = issue_room_token(signer, owner, room_id, "host")

      scene =
        build_conn()
        |> TestAuthHelpers.get_host(host_token, host_priv, "/api/v1/rooms/#{room_id}/scene")
        |> json_response(200)

      rev0 = scene["revision"]
      {:ok, %{"revision" => canon_rev0}} = Rooms.scene(room_id)
      entity_id = hd(scene["entries"])["entity_id"]

      # Simulate another eligible host taking over the lease mid-Save so post-commit
      # `renew_host_lease/2` conflicts after Save CAS commits.
      set_ripple_response(fn ^room_id, :save, _ctx ->
        {:ok, _} = Rooms.activate_as_host_cas(room_id, other)
        :ok
      end)

      resp =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/scene/save",
          %{
            expected_revision: rev0,
            fields: [%{"entity_id" => entity_id, "r" => 0.6, "g" => 0.2, "b" => 0.1, "a" => 1.0}]
          }
        )
        |> json_response(200)

      assert resp["revision"] > rev0
      expected_next = canon_rev0 + 1
      assert {:ok, %{"revision" => ^expected_next}} = Rooms.scene(room_id)
      assert {:ok, %{active_host_sub: ^other}} = Rooms.get(room_id)
    end
  end

  describe ":room_snapshot ripple hook" do
    test "manifest_seal enforces :ok, {:reject, :policy} (422 + no seal/PlaceHashes), and {:error, :backend_down} (500)",
         %{signer: signer} do
      owner = "owner-seal-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-seal"))
      {host_token, _pub, host_priv, _} = issue_room_token(signer, owner, room_id, "host")
      attestation = issue_host_attestation(host_token, host_priv, room_id)

      assert {:ok, rev, _gen, blake3} =
               World.CanonicalManifest.canonical_blake3(room_id, attestation)

      op_chain = String.duplicate("b", 64)

      payload = %{
        host_attestation: attestation,
        revision: rev,
        manifest_blake3: blake3,
        op_chain_hash: op_chain
      }

      # 1. {:reject, :policy} -> 422, no seal issued, PlaceHashes untouched
      flush_ripple_calls()
      set_ripple_response({:reject, :policy})

      resp_reject =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/manifest_seal",
          payload
        )
        |> json_response(422)

      assert resp_reject == %{"error" => "ripple_rejected"}
      refute Map.has_key?(resp_reject, "seal")
      assert_received {:ripple_called, ^room_id, :room_snapshot, ctx}
      assert ctx.operation == :manifest_seal
      assert ctx.actor_sub == owner
      assert ctx.owner_sub == owner
      assert ctx.manifest_blake3 == blake3
      assert ctx.op_chain_hash == op_chain
      assert {:error, :place_hashes_unavailable} = PlaceHashes.resolve(room_id, rev, blake3)

      # 2. {:error, :backend_down} -> 500, no seal issued, PlaceHashes untouched
      flush_ripple_calls()
      set_ripple_response({:error, :backend_down})

      resp_err =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/manifest_seal",
          payload
        )
        |> json_response(500)

      assert resp_err == %{"error" => "ripple_verification_failed"}
      refute Map.has_key?(resp_err, "seal")
      assert {:error, :place_hashes_unavailable} = PlaceHashes.resolve(room_id, rev, blake3)

      # 3. :ok -> 200 and seal issued + PlaceHashes cached
      flush_ripple_calls()
      set_ripple_response(:ok)

      resp_ok =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/manifest_seal",
          payload
        )
        |> json_response(200)

      assert is_binary(resp_ok["seal"])
      assert {:ok, _hashes} = PlaceHashes.resolve(room_id, rev, blake3)
    end

    test "canonical scene entry append and delete enforce :room_snapshot hook without consuming SpawnTicket or mutating DB on reject/error",
         %{signer: signer, assets_signer: assets_signer} do
      owner = "owner-entry-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-entry"))
      {host_token, _pub, host_priv, _} = issue_room_token(signer, owner, room_id, "host")

      scene =
        build_conn()
        |> TestAuthHelpers.get_host(host_token, host_priv, "/api/v1/rooms/#{room_id}/scene")
        |> json_response(200)

      {:ok, %{"revision" => canon_rev0}} = Rooms.scene(room_id)
      blake3 = String.duplicate("c", 64)

      ticket =
        TestSpawnTicketHelpers.spawn_ticket(assets_signer,
          sub: owner,
          room_id: room_id,
          blake3s: [blake3]
        )

      append_payload = %{
        expected_revision: scene["revision"],
        blake3: blake3,
        spawn_ticket: ticket
      }

      # 1. append {:reject, :policy} -> 422, no DB write, ticket NOT consumed
      flush_ripple_calls()
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.post_host_json(
                 host_token,
                 host_priv,
                 "/api/v1/rooms/#{room_id}/scene/entries",
                 append_payload
               )
               |> json_response(422)

      assert_received {:ripple_called, ^room_id, :room_snapshot,
                       %{operation: :append_scene_entry, actor_sub: ^owner, owner_sub: ^owner}}

      assert {:ok, %{"revision" => ^canon_rev0}} = Rooms.scene(room_id)

      # 2. append {:error, :backend_down} -> 500, no DB write, ticket STILL not consumed
      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.post_host_json(
                 host_token,
                 host_priv,
                 "/api/v1/rooms/#{room_id}/scene/entries",
                 append_payload
               )
               |> json_response(500)

      assert {:ok, %{"revision" => ^canon_rev0}} = Rooms.scene(room_id)

      # 3. append :ok -> 200 (proves same ticket was not burned on reject/error)
      set_ripple_response(:ok)

      appended_scene =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/scene/entries",
          append_payload
        )
        |> json_response(200)

      added_entry = Enum.find(appended_scene["entries"], &(&1["blake3"] == blake3))
      assert is_map(added_entry)
      entity_id = added_entry["entity_id"]
      rev1 = appended_scene["revision"]
      canon_rev1 = canon_rev0 + 1

      # 4. delete {:reject, :policy} -> 422, entry remains
      flush_ripple_calls()
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.delete_host_json(
                 host_token,
                 host_priv,
                 "/api/v1/rooms/#{room_id}/scene/entries/#{entity_id}",
                 %{expected_revision: rev1}
               )
               |> json_response(422)

      assert_received {:ripple_called, ^room_id, :room_snapshot,
                       %{
                         operation: :delete_scene_entry,
                         actor_sub: ^owner,
                         owner_sub: ^owner,
                         entity_id: ^entity_id
                       }}

      assert {:ok, %{"revision" => ^canon_rev1}} = Rooms.scene(room_id)

      # 5. delete {:error, :backend_down} -> 500, entry remains
      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.delete_host_json(
                 host_token,
                 host_priv,
                 "/api/v1/rooms/#{room_id}/scene/entries/#{entity_id}",
                 %{expected_revision: rev1}
               )
               |> json_response(500)

      assert {:ok, %{"revision" => ^canon_rev1}} = Rooms.scene(room_id)

      # 6. delete :ok -> 200
      set_ripple_response(:ok)

      assert %{"revision" => rev2} =
               build_conn()
               |> TestAuthHelpers.delete_host_json(
                 host_token,
                 host_priv,
                 "/api/v1/rooms/#{room_id}/scene/entries/#{entity_id}",
                 %{expected_revision: rev1}
               )
               |> json_response(200)

      assert rev2 > rev1
      canon_rev2 = canon_rev1 + 1
      assert {:ok, %{"revision" => ^canon_rev2}} = Rooms.scene(room_id)
    end
  end

  describe ":ownership ripple hook" do
    test "visibility, eligible_hosts, content_rating, kick, denied, room_key/rotate, and set_editor_subs enforce :ownership hook",
         %{signer: signer} do
      owner = "owner-own-#{System.unique_integer([:positive])}"
      other = "other-own-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-own"))

      # visibility
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/visibility", %{visibility: "private"})
               |> json_response(422)

      assert {:ok, "public"} = Rooms.visibility(room_id)

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/visibility", %{visibility: "private"})
               |> json_response(500)

      assert {:ok, "public"} = Rooms.visibility(room_id)

      set_ripple_response(:ok)

      assert %{"visibility" => "private"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/visibility", %{visibility: "private"})
               |> json_response(200)

      assert {:ok, "private"} = Rooms.visibility(room_id)

      # eligible_hosts
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/eligible_hosts", %{subs: [other]})
               |> json_response(422)

      assert {:ok, %{eligible_host_subs: "[]"}} = Rooms.get(room_id)

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/eligible_hosts", %{subs: [other]})
               |> json_response(500)

      assert {:ok, %{eligible_host_subs: "[]"}} = Rooms.get(room_id)

      set_ripple_response(:ok)

      assert %{"eligible_host_subs" => [^other]} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/eligible_hosts", %{subs: [other]})
               |> json_response(200)

      # content_rating
      {:ok, before_rating} = Rooms.get(room_id)
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/content_rating", %{content_rating: "adult_social"})
               |> json_response(422)

      assert {:ok, %{content_rating: "all_ages", room_key_epoch: epoch}} = Rooms.get(room_id)
      assert epoch == before_rating.room_key_epoch

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/content_rating", %{content_rating: "adult_social"})
               |> json_response(500)

      assert {:ok, %{content_rating: "all_ages"}} = Rooms.get(room_id)

      set_ripple_response(:ok)

      assert %{"content_rating" => "adult_social"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/content_rating", %{content_rating: "adult_social"})
               |> json_response(200)

      # kick & denied & room_key/rotate
      {:ok, before_kick} = Rooms.get(room_id)
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/kick", %{sub: other})
               |> json_response(422)

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/denied", %{subs: [other]})
               |> json_response(422)

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/room_key/rotate")
               |> json_response(422)

      {:ok, after_reject_kick} = Rooms.get(room_id)
      assert Rooms.denied_subs(after_reject_kick) == []
      assert after_reject_kick.room_key_epoch == before_kick.room_key_epoch

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/kick", %{sub: other})
               |> json_response(500)

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/denied", %{subs: [other]})
               |> json_response(500)

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/room_key/rotate")
               |> json_response(500)

      set_ripple_response(:ok)

      kick_ok =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, owner)
        |> post("/api/v1/rooms/#{room_id}/kick", %{sub: other})
        |> json_response(200)

      assert kick_ok["denied_subs"] == [other]
      assert kick_ok["room_key_epoch"] > before_kick.room_key_epoch

      denied_ok =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, owner)
        |> put("/api/v1/rooms/#{room_id}/denied", %{subs: []})
        |> json_response(200)

      assert denied_ok["denied_subs"] == []

      rotate_ok =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, owner)
        |> post("/api/v1/rooms/#{room_id}/room_key/rotate")
        |> json_response(200)

      assert rotate_ok["room_key_epoch"] > kick_ok["room_key_epoch"]

      # federated_exhibit (s-1115 + s-1117)
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
                 allow_federated_exhibit: true
               })
               |> json_response(422)

      assert {:ok, %{allow_federated_exhibit: false}} = Rooms.get(room_id)

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
                 allow_federated_exhibit: true
               })
               |> json_response(500)

      assert {:ok, %{allow_federated_exhibit: false}} = Rooms.get(room_id)

      set_ripple_response(:ok)

      assert %{"allow_federated_exhibit" => true} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
                 allow_federated_exhibit: true
               })
               |> json_response(200)

      assert {:ok, %{allow_federated_exhibit: true}} = Rooms.get(room_id)

      # domain set_editor_subs
      set_ripple_response({:reject, :policy})
      assert {:error, :ripple_rejected} = Rooms.set_editor_subs(room_id, owner, [other])
      assert {:ok, room_after_ed_rej} = Rooms.get(room_id)
      assert Rooms.editor_subs(room_after_ed_rej) == []

      set_ripple_response({:error, :backend_down})

      assert {:error, :ripple_verification_failed} =
               Rooms.set_editor_subs(room_id, owner, [other])

      set_ripple_response(:ok)
      assert :ok = Rooms.set_editor_subs(room_id, owner, [other])
      assert {:ok, room_after_ed_ok} = Rooms.get(room_id)
      assert Rooms.editor_subs(room_after_ed_ok) == [other]
    end

    test "handover, accept_handover, and takeover enforce :ownership hook with no DB mutation on reject/error",
         %{signer: signer} do
      owner = "owner-succ-#{System.unique_integer([:positive])}"
      eligible = "eligible-succ-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-succ"))
      assert {:ok, [^eligible]} = Rooms.set_eligible_host_subs(room_id, owner, [eligible])

      # takeover (dormant unclaimed room)
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, eligible)
               |> post("/api/v1/rooms/#{room_id}/takeover")
               |> json_response(422)

      assert {:ok, %{active_host_sub: nil}} = Rooms.get(room_id)

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, eligible)
               |> post("/api/v1/rooms/#{room_id}/takeover")
               |> json_response(500)

      assert {:ok, %{active_host_sub: nil}} = Rooms.get(room_id)

      set_ripple_response(:ok)

      assert %{"active_host_sub" => ^eligible} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, eligible)
               |> post("/api/v1/rooms/#{room_id}/takeover")
               |> json_response(200)

      # handover nominate back to owner
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, eligible)
               |> post("/api/v1/rooms/#{room_id}/handover", %{target_sub: owner})
               |> json_response(422)

      assert {:ok, %{handover_candidate_sub: nil}} = Rooms.get(room_id)

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, eligible)
               |> post("/api/v1/rooms/#{room_id}/handover", %{target_sub: owner})
               |> json_response(500)

      assert {:ok, %{handover_candidate_sub: nil}} = Rooms.get(room_id)

      set_ripple_response(:ok)

      assert %{"handover_candidate_sub" => ^owner} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, eligible)
               |> post("/api/v1/rooms/#{room_id}/handover", %{target_sub: owner})
               |> json_response(200)

      # accept_handover by owner
      set_ripple_response({:reject, :policy})

      assert %{"error" => "ripple_rejected"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/handover/accept")
               |> json_response(422)

      assert {:ok, %{active_host_sub: ^eligible}} = Rooms.get(room_id)

      set_ripple_response({:error, :backend_down})

      assert %{"error" => "ripple_verification_failed"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/handover/accept")
               |> json_response(500)

      assert {:ok, %{active_host_sub: ^eligible}} = Rooms.get(room_id)

      set_ripple_response(:ok)

      assert %{"active_host_sub" => ^owner} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, owner)
               |> post("/api/v1/rooms/#{room_id}/handover/accept")
               |> json_response(200)
    end
  end

  describe ":grant ripple hook" do
    test "POST /tokens enforces :ok, {:reject, :policy} (422 + no token/audit), and {:error, :backend_down} (500 + no token/audit)",
         %{signer: signer} do
      owner = "owner-tok-#{System.unique_integer([:positive])}"
      guest = "guest-tok-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-tok"))
      {pub, _priv} = TestAuthHelpers.session_keypair()
      payload = %{role: "guest", session_pub: TestAuthHelpers.session_pub_b64(pub)}

      now = DateTime.utc_now()
      from_ts = DateTime.add(now, -60, :second)
      to_ts = DateTime.add(now, 60, :second)

      # 1. {:reject, :policy} -> 422, no token, no audit log row
      flush_ripple_calls()
      set_ripple_response({:reject, :policy})

      resp_reject =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, guest)
        |> post("/api/v1/rooms/#{room_id}/tokens", payload)
        |> json_response(422)

      assert resp_reject == %{"error" => "ripple_rejected"}
      refute Map.has_key?(resp_reject, "token")
      refute Map.has_key?(resp_reject, "allocation_token")
      assert_received {:ripple_called, ^room_id, :grant, ctx}
      assert ctx.operation == :room_token
      assert ctx.actor_sub == guest
      assert ctx.owner_sub == owner
      assert ctx.role == "guest"
      assert {:ok, []} = ConnectionAuditLog.list_issuances(guest, room_id, from_ts, to_ts)

      # 2. {:error, :backend_down} -> 500, no token, no audit log row
      set_ripple_response({:error, :backend_down})

      resp_err =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, guest)
        |> post("/api/v1/rooms/#{room_id}/tokens", payload)
        |> json_response(500)

      assert resp_err == %{"error" => "ripple_verification_failed"}
      refute Map.has_key?(resp_err, "token")
      refute Map.has_key?(resp_err, "allocation_token")
      assert {:ok, []} = ConnectionAuditLog.list_issuances(guest, room_id, from_ts, to_ts)

      # 3. :ok -> 200, token + allocation_token + audit row created
      set_ripple_response(:ok)

      resp_ok =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, guest)
        |> post("/api/v1/rooms/#{room_id}/tokens", payload)
        |> json_response(200)

      assert is_binary(resp_ok["token"])
      assert is_binary(resp_ok["allocation_token"])
      assert {:ok, [_row]} = ConnectionAuditLog.list_issuances(guest, room_id, from_ts, to_ts)
    end

    test "POST /place_read enforces :ok, {:reject, :policy} (422 + no JWT), and {:error, :backend_down} (500 + no JWT)",
         %{signer: signer} do
      owner = "owner-pr-#{System.unique_integer([:positive])}"
      guest = "guest-pr-#{System.unique_integer([:positive])}"
      room_id = create_room(signer, owner, unique_room_id("ripple-pr"))

      {host_token, _pub, host_priv, _} = issue_room_token(signer, owner, room_id, "host")
      {guest_token, _gpub, _gpriv, _} = issue_room_token(signer, guest, room_id, "guest")
      attestation = issue_host_attestation(host_token, host_priv, room_id)

      assert {:ok, rev, _gen, blake3} =
               World.CanonicalManifest.canonical_blake3(room_id, attestation)

      %{"seal" => seal} =
        build_conn()
        |> TestAuthHelpers.post_host_json(
          host_token,
          host_priv,
          "/api/v1/rooms/#{room_id}/manifest_seal",
          %{host_attestation: attestation, revision: rev, manifest_blake3: blake3}
        )
        |> json_response(200)

      # 1. {:reject, :policy} -> 422, no place_read JWT
      flush_ripple_calls()
      set_ripple_response({:reject, :policy})

      resp_reject =
        build_conn()
        |> put_req_header("authorization", "Bearer #{guest_token}")
        |> post("/api/v1/rooms/#{room_id}/place_read", %{world_seal: seal})
        |> json_response(422)

      assert resp_reject == %{"error" => "ripple_rejected"}
      refute Map.has_key?(resp_reject, "place_read")
      assert_received {:ripple_called, ^room_id, :grant, ctx}
      assert ctx.operation == :place_read
      assert ctx.actor_sub == guest
      assert ctx.owner_sub == owner
      assert ctx.manifest_blake3 == blake3

      # 2. {:error, :backend_down} -> 500, no place_read JWT
      set_ripple_response({:error, :backend_down})

      resp_err =
        build_conn()
        |> put_req_header("authorization", "Bearer #{guest_token}")
        |> post("/api/v1/rooms/#{room_id}/place_read", %{world_seal: seal})
        |> json_response(500)

      assert resp_err == %{"error" => "ripple_verification_failed"}
      refute Map.has_key?(resp_err, "place_read")

      # 3. :ok -> 200 and place_read JWT issued
      set_ripple_response(:ok)

      resp_ok =
        build_conn()
        |> put_req_header("authorization", "Bearer #{guest_token}")
        |> post("/api/v1/rooms/#{room_id}/place_read", %{world_seal: seal})
        |> json_response(200)

      assert is_binary(resp_ok["place_read"])
    end
  end
end
