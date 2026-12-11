defmodule Assets.PrefabPayloadTest do
  @moduledoc "Tests for x005e Prefab.Payload schema validation."
  use ExUnit.Case, async: true

  alias Assets.Prefab.Payload

  @blake3 String.duplicate("a", 64)
  @blake3b String.duplicate("b", 64)

  # ---------------------------------------------------------------------------
  # Valid payloads
  # ---------------------------------------------------------------------------

  test "minimal valid payload (empty children)" do
    json = ~s({"schema_version":1,"children":[]})
    assert {:ok, %Payload{schema_version: 1, children: []}} = Payload.from_json(json)
  end

  test "child without trs" do
    json = Jason.encode!(%{schema_version: 1, children: [%{local_id: "m0", blake3: @blake3}]})
    assert {:ok, %Payload{children: [child]}} = Payload.from_json(json)
    assert child.local_id == "m0"
    assert child.blake3 == @blake3
    assert is_nil(child.trs)
  end

  test "child with valid trs" do
    json =
      Jason.encode!(%{
        schema_version: 1,
        children: [
          %{
            local_id: "c0",
            blake3: @blake3,
            trs: %{
              translation: [1.0, 2.0, 3.0],
              rotation: [0.0, 0.0, 0.0, 1.0],
              scale: [1.0, 1.0, 1.0]
            }
          }
        ]
      })

    assert {:ok, %Payload{children: [child]}} = Payload.from_json(json)
    assert child.trs.translation == [1.0, 2.0, 3.0]
    assert child.trs.rotation == [0.0, 0.0, 0.0, 1.0]
    assert child.trs.scale == [1.0, 1.0, 1.0]
  end

  test "integer TRS values are coerced to floats" do
    json =
      Jason.encode!(%{
        schema_version: 1,
        children: [
          %{
            local_id: "c0",
            blake3: @blake3,
            trs: %{translation: [1, 2, 3], rotation: [0, 0, 0, 1], scale: [1, 1, 1]}
          }
        ]
      })

    assert {:ok, %Payload{children: [child]}} = Payload.from_json(json)
    assert Enum.all?(child.trs.translation, &is_float/1)
  end

  test "multiple children" do
    json =
      Jason.encode!(%{
        schema_version: 1,
        children: [
          %{local_id: "c0", blake3: @blake3},
          %{local_id: "c1", blake3: @blake3b}
        ]
      })

    assert {:ok, %Payload{children: children}} = Payload.from_json(json)
    assert length(children) == 2
  end

  # ---------------------------------------------------------------------------
  # Round-trip (to_json / from_json)
  # ---------------------------------------------------------------------------

  test "to_json / from_json round-trip preserves logical structure" do
    {:ok, payload} =
      Payload.new(1, [
        %{local_id: "m0", blake3: @blake3, trs: nil},
        %{
          local_id: "m1",
          blake3: @blake3b,
          trs: %{
            translation: [0.5, 1.0, -1.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [2.0, 2.0, 2.0]
          }
        }
      ])

    assert {:ok, json} = Payload.to_json(payload)
    assert {:ok, decoded} = Payload.from_json(json)

    assert decoded.schema_version == payload.schema_version
    assert length(decoded.children) == 2

    [c0, c1] = decoded.children
    assert c0.local_id == "m0"
    assert c0.blake3 == @blake3
    assert is_nil(c0.trs)
    assert c1.local_id == "m1"
    assert c1.trs.scale == [2.0, 2.0, 2.0]
  end

  # ---------------------------------------------------------------------------
  # Invalid payloads
  # ---------------------------------------------------------------------------

  test "rejects unknown schema_version" do
    json = ~s({"schema_version":99,"children":[]})
    assert {:error, {:unsupported_schema_version, 99}} = Payload.from_json(json)
  end

  test "rejects missing schema_version" do
    json = ~s({"children":[]})
    assert {:error, :invalid_payload_shape} = Payload.from_json(json)
  end

  test "rejects invalid JSON" do
    assert {:error, _} = Payload.from_json("not json")
  end

  test "rejects child with missing blake3" do
    json = Jason.encode!(%{schema_version: 1, children: [%{local_id: "c0"}]})
    assert {:error, {:invalid_child, 0, :invalid_child_shape}} = Payload.from_json(json)
  end

  test "rejects child with wrong-length blake3" do
    json = Jason.encode!(%{schema_version: 1, children: [%{local_id: "c0", blake3: "tooshort"}]})
    assert {:error, {:invalid_child, 0, :invalid_child_shape}} = Payload.from_json(json)
  end

  test "rejects child with empty local_id" do
    json = Jason.encode!(%{schema_version: 1, children: [%{local_id: "", blake3: @blake3}]})
    assert {:error, {:invalid_child, 0, :invalid_child_shape}} = Payload.from_json(json)
  end

  test "rejects duplicate local_id (x00c9)" do
    other = String.duplicate("b", 64)

    json =
      Jason.encode!(%{
        schema_version: 1,
        children: [
          %{local_id: "same", blake3: @blake3},
          %{local_id: "same", blake3: other}
        ]
      })

    assert {:error, :duplicate_local_id} = Payload.from_json(json)
  end

  test "rejects non-finite TRS (Inf not possible in JSON but guarded at float level)" do
    # We test non-finite detection by injecting via validate/1 directly
    # (standard JSON cannot encode Inf/NaN, so we test the guard path)
    result =
      Payload.validate(%{
        "schema_version" => 1,
        "children" => [
          %{
            "local_id" => "x",
            "blake3" => @blake3,
            "trs" => %{
              "translation" => [1.0, 2.0, "not_a_number"],
              "rotation" => [0.0, 0.0, 0.0, 1.0],
              "scale" => [1.0, 1.0, 1.0]
            }
          }
        ]
      })

    # "not_a_number" passes the list-length guard but fails the finite_numeric? check
    assert {:error, {:invalid_child, 0, :non_finite_trs}} = result
  end

  test "rejects TRS with wrong vector length" do
    json =
      Jason.encode!(%{
        schema_version: 1,
        children: [
          %{
            local_id: "c",
            blake3: @blake3,
            trs: %{
              translation: [1.0, 2.0],
              rotation: [0.0, 0.0, 0.0, 1.0],
              scale: [1.0, 1.0, 1.0]
            }
          }
        ]
      })

    assert {:error, {:invalid_child, 0, :invalid_trs_shape}} = Payload.from_json(json)
  end

  # ---------------------------------------------------------------------------
  # Schema v2 subtree Prefabs (S13)
  # ---------------------------------------------------------------------------

  test "v2 subtree prefab round-trips empty root + primitive child + light component" do
    subtree = %{
      "root_entity_id" => 10,
      "nodes" => [
        %{
          "entity_id" => 10,
          "parent" => nil,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          },
          "props" => [
            %{"prop_key" => 8, "type" => "bytes", "value" => Base.encode64("LampRoot")},
            %{"prop_key" => 9, "type" => "bool", "value" => true}
          ]
        },
        %{
          "entity_id" => 11,
          "parent" => 10,
          "trs" => %{
            "translation" => [0.0, 1.2, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          },
          "props" => [
            %{"prop_key" => 7, "type" => "f32", "value" => 0.35},
            %{"prop_key" => 14, "type" => "u32", "value" => 1}
          ]
        }
      ],
      "components" => [
        %{
          "component_id" => 1001,
          "owner" => 11,
          "kind" => 2,
          "enabled" => true,
          "props" => [
            %{"prop_key" => 20, "type" => "u32", "value" => 2},
            %{"prop_key" => 22, "type" => "f32", "value" => 12.0}
          ]
        }
      ]
    }

    assert {:ok, payload} = Payload.new(2, [], subtree)
    assert {:ok, json} = Payload.to_json(payload)
    assert {:ok, decoded} = Payload.from_json(json)
    assert decoded.schema_version == 2
    assert decoded.children == []
    assert decoded.subtree["root_entity_id"] == 10
    assert length(decoded.subtree["nodes"]) == 2
    assert length(decoded.subtree["components"]) == 1
  end

  test "v2 subtree rejects undeclared blake3 in node or props (BlobGrant bypass prevention)" do
    subtree = %{
      "root_entity_id" => 10,
      "nodes" => [
        %{
          "entity_id" => 10,
          "parent" => nil,
          "blake3" => @blake3,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          },
          "props" => []
        }
      ],
      "components" => []
    }

    assert {:error, :undeclared_subtree_blake3} = Payload.new(2, [], subtree)

    smuggled_prop_subtree = %{
      "root_entity_id" => 10,
      "nodes" => [
        %{
          "entity_id" => 10,
          "parent" => nil,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          },
          "props" => [
            %{"prop_key" => 3, "type" => "bytes", "value" => Base.encode64(@blake3)}
          ]
        }
      ],
      "components" => []
    }

    assert {:error, :invalid_subtree_blake3} = Payload.new(2, [], smuggled_prop_subtree)
  end

  test "v2 subtree rejects duplicate prop_key smuggling and undeclared typed blake3 props" do
    smuggled_b3 = String.duplicate("b", 64)

    dup_prop_subtree = %{
      "root_entity_id" => 10,
      "nodes" => [
        %{
          "entity_id" => 10,
          "parent" => nil,
          "blake3" => @blake3,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          },
          "props" => [
            %{"prop_key" => 3, "type" => "bytes", "value" => Base.encode64(smuggled_b3)},
            %{"prop_key" => 3, "type" => "bytes", "value" => Base.encode64(@blake3)}
          ]
        }
      ],
      "components" => []
    }

    assert {:error, :duplicate_subtree_prop_key} =
             Payload.from_json(
               Jason.encode!(%{
                 schema_version: 2,
                 children: [%{local_id: "10", blake3: @blake3}],
                 subtree: dup_prop_subtree
               })
             )

    typed_b3_subtree = %{
      "root_entity_id" => 10,
      "nodes" => [
        %{
          "entity_id" => 10,
          "parent" => nil,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          },
          "props" => [
            %{"prop_key" => 99, "type" => "blake3", "value" => smuggled_b3}
          ]
        }
      ],
      "components" => []
    }

    assert {:error, :undeclared_subtree_blake3} = Payload.new(2, [], typed_b3_subtree)
  end

  test "v2 subtree rejects invalid hierarchy, zero rotation, oversized bytes, and TRASH ids" do
    valid_trs = %{
      "translation" => [0.0, 0.0, 0.0],
      "rotation" => [0.0, 0.0, 0.0, 1.0],
      "scale" => [1.0, 1.0, 1.0]
    }

    # Root with non-nil parent
    assert {:error, :invalid_subtree_root_parent} =
             Payload.new(2, [], %{
               "root_entity_id" => 10,
               "nodes" => [
                 %{"entity_id" => 10, "parent" => 99, "trs" => valid_trs, "props" => []}
               ],
               "components" => []
             })

    # Cycle between non-root nodes
    assert {:error, :subtree_parent_cycle} =
             Payload.new(2, [], %{
               "root_entity_id" => 10,
               "nodes" => [
                 %{"entity_id" => 10, "parent" => nil, "trs" => valid_trs, "props" => []},
                 %{"entity_id" => 11, "parent" => 12, "trs" => valid_trs, "props" => []},
                 %{"entity_id" => 12, "parent" => 11, "trs" => valid_trs, "props" => []}
               ],
               "components" => []
             })

    # Zero rotation quaternion
    assert {:error, :invalid_trs_shape} =
             Payload.new(2, [], %{
               "root_entity_id" => 10,
               "nodes" => [
                 %{
                   "entity_id" => 10,
                   "parent" => nil,
                   "trs" => %{valid_trs | "rotation" => [0.0, 0.0, 0.0, 0.0]},
                   "props" => []
                 }
               ],
               "components" => []
             })

    # Raw bytes > 1024B
    assert {:error, :subtree_prop_bytes_exceeded} =
             Payload.new(2, [], %{
               "root_entity_id" => 10,
               "nodes" => [
                 %{
                   "entity_id" => 10,
                   "parent" => nil,
                   "trs" => valid_trs,
                   "props" => [
                     %{
                       "prop_key" => 8,
                       "type" => "bytes",
                       "value" => Base.encode64(String.duplicate("a", 1025))
                     }
                   ]
                 }
               ],
               "components" => []
             })

    # TRASH_ENTITY_ID (0xFFFF_FFFF) rejected
    assert {:error, :invalid_subtree_shape} =
             Payload.new(2, [], %{
               "root_entity_id" => 4_294_967_295,
               "nodes" => [
                 %{
                   "entity_id" => 4_294_967_295,
                   "parent" => nil,
                   "trs" => valid_trs,
                   "props" => []
                 }
               ],
               "components" => []
             })
  end
end
