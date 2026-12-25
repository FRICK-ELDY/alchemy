//! Test fixture builders for `skinned_decode` unit tests (s-1149).

use glam::Mat4;

pub(super) fn pack_glb(json: &str, bin: &[u8]) -> Vec<u8> {
    let mut json_bytes = json.as_bytes().to_vec();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = bin.to_vec();
    while !bin_bytes.len().is_multiple_of(4) {
        bin_bytes.push(0);
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());

    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // JSON
    out.extend_from_slice(&json_bytes);

    out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // BIN
    out.extend_from_slice(&bin_bytes);
    out
}

pub(super) struct SkinnedFixtureSpec<'a> {
    pub(super) joints_per_vert: [[u16; 4]; 3],
    pub(super) weights_per_vert: [[f32; 4]; 3],
    pub(super) include_skin: bool,
    pub(super) skin_joint_count: usize,
    pub(super) morph_count: usize,
    pub(super) nodes_json: &'a str,
    pub(super) extensions_json: Option<&'a str>,
    pub(super) materials_json: Option<&'a str>,
}

pub(super) fn build_skinned_glb_and_bin(spec: &SkinnedFixtureSpec<'_>) -> (String, Vec<u8>) {
    let mut bin = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();

    // 0: POSITION (3 verts)
    let pos_off = bin.len();
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    for p in positions {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let pos_len = bin.len() - pos_off;
    buffer_views.push(format!(
        r#"{{"buffer":0,"byteOffset":{pos_off},"byteLength":{pos_len}}}"#
    ));
    accessors.push(
        r#"{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}"#
            .to_string(),
    );

    // 1: INDICES (3 u16)
    let idx_off = bin.len();
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_len = bin.len() - idx_off;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    buffer_views.push(format!(
        r#"{{"buffer":0,"byteOffset":{idx_off},"byteLength":{idx_len}}}"#
    ));
    accessors
        .push(r#"{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}"#.to_string());

    let mut prim_attrs = vec![r#""POSITION":0"#.to_string()];

    let skins_json = if spec.include_skin {
        let j_off = bin.len();
        for j in spec.joints_per_vert {
            for c in j {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let j_len = bin.len() - j_off;
        let j_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{j_off},"byteLength":{j_len}}}"#
        ));
        let j_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{j_bv},"componentType":5123,"count":3,"type":"VEC4"}}"#
        ));
        prim_attrs.push(format!(r#""JOINTS_0":{j_acc}"#));

        let w_off = bin.len();
        for w in spec.weights_per_vert {
            for c in w {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let w_len = bin.len() - w_off;
        let w_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{w_off},"byteLength":{w_len}}}"#
        ));
        let w_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{w_bv},"componentType":5126,"count":3,"type":"VEC4"}}"#
        ));
        prim_attrs.push(format!(r#""WEIGHTS_0":{w_acc}"#));

        let ibm_off = bin.len();
        let ident = Mat4::IDENTITY.to_cols_array();
        for _ in 0..spec.skin_joint_count {
            for c in ident {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let ibm_len = bin.len() - ibm_off;
        let ibm_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{ibm_off},"byteLength":{ibm_len}}}"#
        ));
        let ibm_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{ibm_bv},"componentType":5126,"count":{},"type":"MAT4"}}"#,
            spec.skin_joint_count
        ));

        let joint_list: Vec<String> = (0..spec.skin_joint_count).map(|i| i.to_string()).collect();
        format!(
            r#","skins":[{{"inverseBindMatrices":{ibm_acc},"joints":[{}]}}]"#,
            joint_list.join(",")
        )
    } else {
        String::new()
    };

    let mut targets_entries = Vec::new();
    let mut target_names = Vec::new();
    if spec.morph_count > 0 {
        let m_off = bin.len();
        let deltas: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.0, 0.05, 0.0], [0.0, 0.0, 0.0]];
        for d in deltas {
            for c in d {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let m_len = bin.len() - m_off;
        let m_bv = buffer_views.len();
        buffer_views.push(format!(
            r#"{{"buffer":0,"byteOffset":{m_off},"byteLength":{m_len}}}"#
        ));
        let m_acc = accessors.len();
        accessors.push(format!(
            r#"{{"bufferView":{m_bv},"componentType":5126,"count":3,"type":"VEC3"}}"#
        ));
        for t in 0..spec.morph_count {
            targets_entries.push(format!(r#"{{"POSITION":{m_acc}}}"#));
            target_names.push(format!(r#""Blend_{t}""#));
        }
    }

    let targets_json = if targets_entries.is_empty() {
        String::new()
    } else {
        format!(r#","targets":[{}]"#, targets_entries.join(","))
    };
    let extras_json = if target_names.is_empty() {
        String::new()
    } else {
        format!(
            r#","extras":{{"targetNames":[{}]}}"#,
            target_names.join(",")
        )
    };
    let materials_clause = spec
        .materials_json
        .map(|m| format!(r#","materials":{m}"#))
        .unwrap_or_default();
    let prim_mat_clause = if spec.materials_json.is_some() {
        r#","material":0"#
    } else {
        ""
    };
    let extensions_clause = spec
        .extensions_json
        .map(|e| format!(r#","extensions":{e}"#))
        .unwrap_or_default();

    let json = format!(
        r#"{{
            "asset":{{"version":"2.0"}},
            "buffers":[{{"byteLength":{}}}],
            "bufferViews":[{}],
            "accessors":[{}],
            "nodes":{},
            "meshes":[{{
                "primitives":[{{
                    "attributes":{{{}}},
                    "indices":1
                    {prim_mat_clause}
                    {targets_json}
                }}]
                {extras_json}
            }}]
            {skins_json}
            {materials_clause}
            {extensions_clause}
        }}"#,
        bin.len(),
        buffer_views.join(","),
        accessors.join(","),
        spec.nodes_json,
        prim_attrs.join(",")
    );
    (json, bin)
}

pub(super) fn standard_15_bone_nodes_json() -> &'static str {
    r#"[
        {"name":"Hips","children":[1,9,12]},
        {"name":"Spine","children":[2,3,6]},
        {"name":"Head","children":[15]},
        {"name":"LeftUpperArm","children":[4]},
        {"name":"LeftLowerArm","children":[5]},
        {"name":"LeftHand"},
        {"name":"RightUpperArm","children":[7]},
        {"name":"RightLowerArm","children":[8]},
        {"name":"RightHand"},
        {"name":"LeftUpperLeg","children":[10]},
        {"name":"LeftLowerLeg","children":[11]},
        {"name":"LeftFoot"},
        {"name":"RightUpperLeg","children":[13]},
        {"name":"RightLowerLeg","children":[14]},
        {"name":"RightFoot"},
        {"name":"HairRoot","translation":[0.0,-0.1,0.0],"children":[16]},
        {"name":"HairTip","translation":[0.0,-0.1,0.0]}
    ]"#
}
