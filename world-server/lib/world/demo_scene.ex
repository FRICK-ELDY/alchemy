defmodule World.DemoScene do
  @moduledoc """
  Default room scene definition (x0027 / P4 minimal + x002c initial TRS / x004d).

  Guarantees: SSoT for demo entries + procedural box components (`components`, s-808) +
  locomotion assigned at room create;
  `@user_roots` length is the room Presence capacity (contiguous user_root
  entity ids from `World.Protocol.user_root_entity_first/0`; spawn pose and
  tint are paired per entry).
  Non-guarantees: UGC editing; shared-sim; EntityKind taxonomy; collider scale;
  runtime resize of slots after host boot.

  Rust mirror: `alchemy_shared_sim::demo::demo_scene_entries` (`entries` drift is
  caught by the shared ManifestSeal blake3 vector `World.DemoSceneVector` / x0079)
  and `alchemy_shared_sim::demo::seed_demo_scene_components` (`components` are not
  hashed in ManifestSeal; keep both definitions in lockstep manually / via unit tests).
  Band constants live in `World.Protocol` (not here).
  """

  @coin_blake3 "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
  @box_half 0.25
  @box_spacing 0.8
  @box_center_z 3.5

  # ComponentKind discriminants (mirror of `alchemy_shared_sim::ComponentKind`).
  @kind_material 1
  @kind_object_root 4
  @kind_grabbable 5
  @kind_box_mesh 6
  @kind_mesh_renderer 7
  @kind_box_collider 8
  @kind_rigid_body 17

  # FieldIds (mirror of `alchemy_protocol::edit_field_id`).
  @field_box_mesh_size 61
  @field_mesh_renderer_mesh 63
  @field_mesh_renderer_material 64
  @field_box_collider_size 65
  @field_rigid_body_motion_type 1700
  @field_rigid_body_mass 1701

  # 45° yaw (xyzw) for center grabbable box — exercises Manifest→AVBD rotation.
  # Rust mirror: `alchemy_shared_sim::demo` uses post-normalize `f64::from_bits`
  # (Jason decimal ≠ Rust literal by 1 ULP; regenerate via scripts/regen_demo_scene_vector.exs).
  @yaw45_qy 0.3826834323650898
  @yaw45_qw 0.9238795325112867

  @box_palette [
    {0.90, 0.35, 0.30},
    {0.90, 0.60, 0.20},
    {0.85, 0.80, 0.25},
    {0.35, 0.75, 0.35},
    {0.25, 0.70, 0.75},
    {0.30, 0.45, 0.90},
    {0.55, 0.35, 0.85},
    {0.85, 0.35, 0.70},
    {0.70, 0.70, 0.75}
  ]

  # Presence capacity = length. Each tuple is {{x,y,z}, {r,g,b}} so spawn/color stay paired (x004d).
  @user_roots [
    {{0.0, 1.6, 6.0}, {0.4, 0.7, 1.0}},
    {{1.5, 1.6, 6.0}, {1.0, 0.55, 0.25}},
    {{-1.5, 1.6, 6.0}, {0.45, 0.9, 0.5}},
    {{3.0, 1.6, 6.0}, {0.9, 0.45, 0.85}}
  ]

  @doc "Fresh demo scene map for a newly created room."
  @spec build() :: map()
  def build do
    %{
      "revision" => 1,
      "locomotion" => %{
        "mode" => "noclip",
        "move_speed" => 4.0
      },
      "entries" => coin_entry() ++ user_root_entries() ++ box_entries() ++ static_box_entry(),
      "components" => box_components()
    }
  end

  defp identity_trs do
    %{
      "qx" => 0.0,
      "qy" => 0.0,
      "qz" => 0.0,
      "qw" => 1.0,
      "sx" => 1.0,
      "sy" => 1.0,
      "sz" => 1.0
    }
  end

  defp coin_entry do
    [
      Map.merge(
        %{
          "entity_id" => 1,
          "blake3" => @coin_blake3,
          "x" => 0.0,
          "y" => 5.0,
          "z" => 0.0,
          "half_extent" => 0.0,
          "flags" => 0,
          "r" => 0.2,
          "g" => 0.9,
          "b" => 0.4,
          "a" => 1.0
        },
        identity_trs()
      )
    ]
  end

  defp user_root_entries do
    first = World.Protocol.user_root_entity_first()

    Enum.with_index(@user_roots)
    |> Enum.map(fn {{{x, y, z}, {r, g, b}}, i} ->
      Map.merge(
        %{
          "entity_id" => first + i,
          "blake3" => "",
          "x" => x,
          "y" => y,
          "z" => z,
          "half_extent" => 0.0,
          "flags" => 0,
          "r" => r,
          "g" => g,
          "b" => b,
          "a" => 1.0
        },
        identity_trs()
      )
    end)
  end

  defp box_entries do
    Enum.with_index(@box_palette)
    |> Enum.map(fn {{r, g, b}, i} ->
      row = div(i, 3)
      col = rem(i, 3)
      x = (col - 1) * @box_spacing
      z = @box_center_z + (row - 1) * @box_spacing

      trs =
        if i == 4 do
          # Center box: yaw 45° + mild X scale (visible Manifest TRS demo).
          %{
            "qx" => 0.0,
            "qy" => @yaw45_qy,
            "qz" => 0.0,
            "qw" => @yaw45_qw,
            "sx" => 1.5,
            "sy" => 1.0,
            "sz" => 1.0
          }
        else
          identity_trs()
        end

      Map.merge(
        %{
          "entity_id" => 10 + i,
          "blake3" => "",
          "x" => x,
          "y" => @box_half,
          "z" => z,
          "half_extent" => 0.0,
          "flags" => 0,
          "r" => r,
          "g" => g,
          "b" => b,
          "a" => 1.0
        },
        trs
      )
    end)
  end

  # Static (non-physics / non-grabbable) procedural box for Inspector POS + Undo/Redo verification.
  defp static_box_entry do
    [
      Map.merge(
        %{
          "entity_id" => 19,
          "blake3" => "",
          "x" => 1.8,
          "y" => @box_half,
          "z" => @box_center_z,
          "half_extent" => 0.0,
          "flags" => 0,
          "r" => 0.85,
          "g" => 0.85,
          "b" => 0.90,
          "a" => 1.0
        },
        identity_trs()
      )
    ]
  end

  # Procedural box components for entities 10..19 (s-808):
  # - All 10 boxes: ObjectRoot, BoxMesh, Material (PBS Metallic), MeshRenderer (explicit refs), BoxCollider.
  # - 3x3 grid (10..18): additionally Grabbable + RigidBody (Dynamic, mass 1.0) for AVBD physics.
  # - Static box (19): no Grabbable / RigidBody.
  defp box_components do
    size_hex = encode_f32x3_hex(@box_half, @box_half, @box_half)
    dynamic_hex = encode_u32_hex(0)
    mass_hex = encode_f32_hex(1.0)

    Enum.flat_map(10..19, fn eid ->
      base = eid * 100
      object_root_cid = base + 1
      box_mesh_cid = base + 2
      material_cid = base + 3
      mesh_renderer_cid = base + 4
      box_collider_cid = base + 5

      common = [
        component_record(object_root_cid, eid, @kind_object_root, []),
        component_record(box_mesh_cid, eid, @kind_box_mesh, [
          prop_record(@field_box_mesh_size, size_hex)
        ]),
        component_record(material_cid, eid, @kind_material, []),
        component_record(mesh_renderer_cid, eid, @kind_mesh_renderer, [
          prop_record(@field_mesh_renderer_mesh, encode_u64_hex(box_mesh_cid)),
          prop_record(@field_mesh_renderer_material, encode_u64_hex(material_cid))
        ]),
        component_record(box_collider_cid, eid, @kind_box_collider, [
          prop_record(@field_box_collider_size, size_hex)
        ])
      ]

      if eid <= 18 do
        grabbable_cid = base + 6
        rigid_body_cid = base + 7

        common ++
          [
            component_record(grabbable_cid, eid, @kind_grabbable, []),
            component_record(rigid_body_cid, eid, @kind_rigid_body, [
              prop_record(@field_rigid_body_motion_type, dynamic_hex),
              prop_record(@field_rigid_body_mass, mass_hex)
            ])
          ]
      else
        common
      end
    end)
  end

  defp component_record(cid, owner, kind, props) do
    %{
      "component_id" => cid,
      "owner_entity_id" => owner,
      "kind" => kind,
      "enabled" => true,
      "props" => props
    }
  end

  defp prop_record(key, value_hex) do
    %{"prop_key" => key, "value_hex" => value_hex}
  end

  defp encode_u32_hex(v), do: Base.encode16(<<v::little-unsigned-32>>, case: :lower)
  defp encode_u64_hex(v), do: Base.encode16(<<v::little-unsigned-64>>, case: :lower)
  defp encode_f32_hex(v), do: Base.encode16(<<v::little-float-32>>, case: :lower)

  defp encode_f32x3_hex(x, y, z) do
    Base.encode16(
      <<x::little-float-32, y::little-float-32, z::little-float-32>>,
      case: :lower
    )
  end
end
