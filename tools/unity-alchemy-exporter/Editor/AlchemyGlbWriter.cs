// SPDX-License-Identifier: MPL-2.0
// Pure C# GLB 2.0 writer embedding meshes, skins, BlendShapes, right-handed transforms,
// and the ALCHEMY_avatar v1 glTF extension.

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

namespace Alchemy.AvatarExporter
{
    public static class AlchemyGlbWriter
    {
        private const uint GlbMagic = 0x46546C67;
        private const uint GlbVersion = 2;
        private const uint ChunkTypeJson = 0x4E4F534A;
        private const uint ChunkTypeBin = 0x004E4942;

        private sealed class BufferBuilder
        {
            public readonly MemoryStream Stream = new MemoryStream();
            public readonly List<string> BufferViews = new List<string>();
            public readonly List<string> Accessors = new List<string>();

            public int AppendBufferView(byte[] data, int? target = null)
            {
                Align4();
                var offset = (int)Stream.Length;
                Stream.Write(data, 0, data.Length);
                var idx = BufferViews.Count;
                var targetClause = target.HasValue ? $",\"target\":{target.Value}" : string.Empty;
                BufferViews.Add($"{{\"buffer\":0,\"byteOffset\":{offset},\"byteLength\":{data.Length}{targetClause}}}");
                return idx;
            }

            public int AddAccessor(int bv, int componentType, int count, string type, string minMax = null)
            {
                var idx = Accessors.Count;
                var extra = string.IsNullOrEmpty(minMax) ? string.Empty : $",{minMax}";
                Accessors.Add(
                    $"{{\"bufferView\":{bv},\"componentType\":{componentType},\"count\":{count},\"type\":\"{type}\"{extra}}}"
                );
                return idx;
            }

            private void Align4()
            {
                while (Stream.Length % 4 != 0) Stream.WriteByte(0);
            }
        }

        public static void WriteGlb(AlchemyExportSnapshot snapshot, string outputPath)
        {
            if (snapshot == null) throw new ArgumentNullException(nameof(snapshot));
            if (string.IsNullOrWhiteSpace(outputPath)) throw new ArgumentException("Output path is empty.", nameof(outputPath));

            var bb = new BufferBuilder();
            var jsonText = BuildGltfJson(snapshot, bb);
            var jsonBytes = PadTo4(Encoding.UTF8.GetBytes(jsonText), 0x20);
            var binBytes = PadTo4(bb.Stream.ToArray(), 0x00);

            var totalLength = 12 + 8 + jsonBytes.Length + (binBytes.Length > 0 ? 8 + binBytes.Length : 0);
            var dir = Path.GetDirectoryName(outputPath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);

            using (var fs = new FileStream(outputPath, FileMode.Create, FileAccess.Write, FileShare.None))
            using (var bw = new BinaryWriter(fs))
            {
                bw.Write(GlbMagic);
                bw.Write(GlbVersion);
                bw.Write((uint)totalLength);
                bw.Write((uint)jsonBytes.Length);
                bw.Write(ChunkTypeJson);
                bw.Write(jsonBytes);
                if (binBytes.Length > 0)
                {
                    bw.Write((uint)binBytes.Length);
                    bw.Write(ChunkTypeBin);
                    bw.Write(binBytes);
                }
            }
        }

        private static string BuildGltfJson(AlchemyExportSnapshot snap, BufferBuilder bb)
        {
            var meshJsonList = new List<string>();
            var skinJsonList = new List<string>();
            var nodeToMeshSkin = new Dictionary<int, (int MeshIdx, int SkinIdx)>();

            foreach (var smr in snap.SkinnedRenderers)
            {
                var mesh = smr.sharedMesh;
                if (mesh == null || mesh.vertexCount == 0) continue;
                var bones = smr.bones;
                var validJointCount = bones != null ? Math.Min(bones.Length, 256) : 0;
                var meshIdx = meshJsonList.Count;
                meshJsonList.Add(EncodeSkinnedMesh(smr, mesh, snap, bb, validJointCount));
                var skinIdx = -1;
                if (validJointCount > 0)
                {
                    skinIdx = skinJsonList.Count;
                    skinJsonList.Add(EncodeSkin(smr, mesh, snap, bb, validJointCount));
                }
                if (snap.NodeIndices.TryGetValue(smr.transform, out var nIdx))
                {
                    nodeToMeshSkin[nIdx] = (meshIdx, skinIdx);
                }
            }

            var sb = new StringBuilder(16384);
            sb.Append("{\"asset\":{\"version\":\"2.0\",\"generator\":\"AlchemyUnityExporter 0.1.0\"}");
            sb.Append(",\"extensionsUsed\":[\"ALCHEMY_avatar\"]");
            sb.Append(",\"scene\":0,\"scenes\":[{\"nodes\":[0]}]");

            sb.Append(",\"nodes\":[");
            for (var i = 0; i < snap.Nodes.Count; i++)
            {
                if (i > 0) sb.Append(',');
                var t = snap.Nodes[i];
                sb.Append("{\"name\":");
                AlchemyAvatarExtensionData.AppendJsonString(sb, t.name);
                // Convert Unity left-handed TRS to glTF right-handed TRS (invert X).
                var p = t.localPosition;
                var r = t.localRotation;
                var s = t.localScale;
                sb.Append(",\"translation\":[").Append(Fmt(-p.x)).Append(',').Append(Fmt(p.y)).Append(',').Append(Fmt(p.z)).Append(']');
                sb.Append(",\"rotation\":[").Append(Fmt(r.x)).Append(',').Append(Fmt(-r.y)).Append(',').Append(Fmt(-r.z)).Append(',').Append(Fmt(r.w)).Append(']');
                sb.Append(",\"scale\":[").Append(Fmt(s.x, 1f)).Append(',').Append(Fmt(s.y, 1f)).Append(',').Append(Fmt(s.z, 1f)).Append(']');
                if (nodeToMeshSkin.TryGetValue(i, out var ms))
                {
                    sb.Append(",\"mesh\":").Append(ms.MeshIdx);
                    if (ms.SkinIdx >= 0) sb.Append(",\"skin\":").Append(ms.SkinIdx);
                }
                if (t.childCount > 0)
                {
                    sb.Append(",\"children\":[");
                    var first = true;
                    for (var c = 0; c < t.childCount; c++)
                    {
                        if (snap.NodeIndices.TryGetValue(t.GetChild(c), out var cIdx))
                        {
                            if (!first) sb.Append(',');
                            first = false;
                            sb.Append(cIdx);
                        }
                    }
                    sb.Append(']');
                }
                sb.Append('}');
            }
            sb.Append(']');

            if (meshJsonList.Count > 0) sb.Append(",\"meshes\":[").Append(string.Join(",", meshJsonList)).Append(']');
            if (skinJsonList.Count > 0) sb.Append(",\"skins\":[").Append(string.Join(",", skinJsonList)).Append(']');

            sb.Append(",\"materials\":[");
            for (var i = 0; i < snap.Materials.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append("{\"name\":");
                AlchemyAvatarExtensionData.AppendJsonString(sb, snap.Materials[i].name);
                sb.Append('}');
            }
            sb.Append(']');

            if (bb.Accessors.Count > 0) sb.Append(",\"accessors\":[").Append(string.Join(",", bb.Accessors)).Append(']');
            if (bb.BufferViews.Count > 0) sb.Append(",\"bufferViews\":[").Append(string.Join(",", bb.BufferViews)).Append(']');
            if (bb.Stream.Length > 0) sb.Append(",\"buffers\":[{\"byteLength\":").Append(bb.Stream.Length).Append("}]");

            sb.Append(",\"extensions\":{\"ALCHEMY_avatar\":");
            sb.Append(snap.Extension.ToJson());
            sb.Append("}}");
            return sb.ToString();
        }

        private static string EncodeSkinnedMesh(
            SkinnedMeshRenderer smr, Mesh mesh, AlchemyExportSnapshot snap, BufferBuilder bb, int validJointCount)
        {
            var verts = mesh.vertices;
            var norms = mesh.normals;
            var uvs = mesh.uv;
            var bws = mesh.boneWeights;
            var vCount = verts.Length;

            var posAcc = WriteVec3Array(verts, invertX: true, bb, includeMinMax: true);
            var normAcc = norms != null && norms.Length == vCount
                ? WriteVec3Array(norms, invertX: true, bb, includeMinMax: false)
                : -1;
            var uvAcc = uvs != null && uvs.Length == vCount ? WriteVec2Array(uvs, bb) : -1;
            var (jointsAcc, weightsAcc) = validJointCount > 0
                ? WriteSkinWeights(bws, vCount, validJointCount, bb)
                : (-1, -1);

            var targetNames = new List<string>();
            var targetAccs = new List<string>();
            var shapeCount = Math.Min(mesh.blendShapeCount, 64);
            var dVerts = new Vector3[vCount];
            var dNorms = new Vector3[vCount];
            var dTans = new Vector3[vCount];
            for (var s = 0; s < shapeCount; s++)
            {
                var frameCount = mesh.GetBlendShapeFrameCount(s);
                if (frameCount <= 0) continue;
                mesh.GetBlendShapeFrameVertices(s, frameCount - 1, dVerts, dNorms, dTans);
                var dPosAcc = WriteVec3Array(dVerts, invertX: true, bb, includeMinMax: true);
                targetAccs.Add($"{{\"POSITION\":{dPosAcc}}}");
                var nameSb = new StringBuilder();
                AlchemyAvatarExtensionData.AppendJsonString(nameSb, mesh.GetBlendShapeName(s));
                targetNames.Add(nameSb.ToString());
            }

            var prims = new List<string>();
            for (var sub = 0; sub < mesh.subMeshCount; sub++)
            {
                var indices = mesh.GetIndices(sub);
                var idxBytes = new byte[indices.Length * 4];
                for (var i = 0; i < indices.Length; i += 3)
                {
                    if (i + 2 >= indices.Length) break;
                    // Flip winding for left-handed -> right-handed X inversion.
                    Buffer.BlockCopy(BitConverter.GetBytes((uint)indices[i]), 0, idxBytes, i * 4, 4);
                    Buffer.BlockCopy(BitConverter.GetBytes((uint)indices[i + 2]), 0, idxBytes, (i + 1) * 4, 4);
                    Buffer.BlockCopy(BitConverter.GetBytes((uint)indices[i + 1]), 0, idxBytes, (i + 2) * 4, 4);
                }
                var idxBv = bb.AppendBufferView(idxBytes, 34963);
                var idxAcc = bb.AddAccessor(idxBv, 5125, indices.Length, "SCALAR");

                var attrs = new StringBuilder();
                attrs.Append($"\"POSITION\":{posAcc}");
                if (normAcc >= 0) attrs.Append($",\"NORMAL\":{normAcc}");
                if (uvAcc >= 0) attrs.Append($",\"TEXCOORD_0\":{uvAcc}");
                if (jointsAcc >= 0 && weightsAcc >= 0) attrs.Append($",\"JOINTS_0\":{jointsAcc},\"WEIGHTS_0\":{weightsAcc}");

                var matClause = string.Empty;
                if (sub < smr.sharedMaterials.Length && smr.sharedMaterials[sub] != null &&
                    snap.MaterialIndices.TryGetValue(smr.sharedMaterials[sub], out var matIdx))
                {
                    matClause = $",\"material\":{matIdx}";
                }
                var targetsClause = targetAccs.Count > 0 ? $",\"targets\":[{string.Join(",", targetAccs)}]" : string.Empty;
                prims.Add($"{{\"attributes\":{{{attrs}}},\"indices\":{idxAcc}{matClause}{targetsClause}}}");
            }

            var extrasClause = targetNames.Count > 0 ? $",\"extras\":{{\"targetNames\":[{string.Join(",", targetNames)}]}}" : string.Empty;
            return $"{{\"primitives\":[{string.Join(",", prims)}]{extrasClause}}}";
        }

        private static string EncodeSkin(
            SkinnedMeshRenderer smr, Mesh mesh, AlchemyExportSnapshot snap, BufferBuilder bb, int validJointCount)
        {
            var bones = smr.bones;
            var bindposes = mesh.bindposes;
            var jointIndices = new List<int>(validJointCount);
            var ibmBytes = new List<byte>(validJointCount * 64);

            for (var i = 0; i < validJointCount; i++)
            {
                var bone = bones[i];
                var nIdx = bone != null && snap.NodeIndices.TryGetValue(bone, out var found) ? found : 0;
                jointIndices.Add(nIdx);
                var m = i < bindposes.Length ? bindposes[i] : Matrix4x4.identity;
                // Conjugate by S = diag(-1, 1, 1, 1) to convert left-handed Unity IBM to right-handed glTF.
                for (var col = 0; col < 4; col++)
                {
                    for (var row = 0; row < 4; row++)
                    {
                        var v = m[row, col];
                        if (float.IsNaN(v) || float.IsInfinity(v)) v = row == col ? 1f : 0f;
                        if ((row == 0) ^ (col == 0)) v = -v;
                        ibmBytes.AddRange(BitConverter.GetBytes(v));
                    }
                }
            }
            var ibmBv = bb.AppendBufferView(ibmBytes.ToArray());
            var ibmAcc = bb.AddAccessor(ibmBv, 5126, jointIndices.Count, "MAT4");
            return $"{{\"inverseBindMatrices\":{ibmAcc},\"joints\":[{string.Join(",", jointIndices)}]}}";
        }

        private static int WriteVec3Array(Vector3[] arr, bool invertX, BufferBuilder bb, bool includeMinMax)
        {
            var bytes = new byte[arr.Length * 12];
            var min = new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
            var max = new Vector3(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);
            for (var i = 0; i < arr.Length; i++)
            {
                var x = Sanitize(invertX ? -arr[i].x : arr[i].x);
                var y = Sanitize(arr[i].y);
                var z = Sanitize(arr[i].z);
                min = Vector3.Min(min, new Vector3(x, y, z));
                max = Vector3.Max(max, new Vector3(x, y, z));
                Buffer.BlockCopy(BitConverter.GetBytes(x), 0, bytes, i * 12, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(y), 0, bytes, i * 12 + 4, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(z), 0, bytes, i * 12 + 8, 4);
            }
            var bv = bb.AppendBufferView(bytes, 34962);
            var minMax = includeMinMax && arr.Length > 0
                ? $"\"min\":[{Fmt(min.x)},{Fmt(min.y)},{Fmt(min.z)}],\"max\":[{Fmt(max.x)},{Fmt(max.y)},{Fmt(max.z)}]"
                : null;
            return bb.AddAccessor(bv, 5126, arr.Length, "VEC3", minMax);
        }

        private static int WriteVec2Array(Vector2[] arr, BufferBuilder bb)
        {
            var bytes = new byte[arr.Length * 8];
            for (var i = 0; i < arr.Length; i++)
            {
                Buffer.BlockCopy(BitConverter.GetBytes(Sanitize(arr[i].x)), 0, bytes, i * 8, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(Sanitize(1.0f - arr[i].y)), 0, bytes, i * 8 + 4, 4);
            }
            var bv = bb.AppendBufferView(bytes, 34962);
            return bb.AddAccessor(bv, 5126, arr.Length, "VEC2");
        }

        private static (int JointsAcc, int WeightsAcc) WriteSkinWeights(
            BoneWeight[] bws, int vCount, int validJointCount, BufferBuilder bb)
        {
            var jBytes = new byte[vCount * 8];
            var wBytes = new byte[vCount * 16];
            for (var i = 0; i < vCount; i++)
            {
                var bw = bws != null && i < bws.Length ? bws[i] : default;
                var j0 = bw.boneIndex0 >= 0 && bw.boneIndex0 < validJointCount ? bw.boneIndex0 : 0;
                var j1 = bw.boneIndex1 >= 0 && bw.boneIndex1 < validJointCount ? bw.boneIndex1 : 0;
                var j2 = bw.boneIndex2 >= 0 && bw.boneIndex2 < validJointCount ? bw.boneIndex2 : 0;
                var j3 = bw.boneIndex3 >= 0 && bw.boneIndex3 < validJointCount ? bw.boneIndex3 : 0;
                var w0 = bw.boneIndex0 >= 0 && bw.boneIndex0 < validJointCount ? Math.Max(0f, Sanitize(bw.weight0)) : 0f;
                var w1 = bw.boneIndex1 >= 0 && bw.boneIndex1 < validJointCount ? Math.Max(0f, Sanitize(bw.weight1)) : 0f;
                var w2 = bw.boneIndex2 >= 0 && bw.boneIndex2 < validJointCount ? Math.Max(0f, Sanitize(bw.weight2)) : 0f;
                var w3 = bw.boneIndex3 >= 0 && bw.boneIndex3 < validJointCount ? Math.Max(0f, Sanitize(bw.weight3)) : 0f;
                var sum = w0 + w1 + w2 + w3;
                if (sum <= 1e-6f) { j0 = 0; w0 = 1f; w1 = w2 = w3 = 0f; sum = 1f; }
                Buffer.BlockCopy(BitConverter.GetBytes((ushort)j0), 0, jBytes, i * 8, 2);
                Buffer.BlockCopy(BitConverter.GetBytes((ushort)j1), 0, jBytes, i * 8 + 2, 2);
                Buffer.BlockCopy(BitConverter.GetBytes((ushort)j2), 0, jBytes, i * 8 + 4, 2);
                Buffer.BlockCopy(BitConverter.GetBytes((ushort)j3), 0, jBytes, i * 8 + 6, 2);
                Buffer.BlockCopy(BitConverter.GetBytes(w0 / sum), 0, wBytes, i * 16, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(w1 / sum), 0, wBytes, i * 16 + 4, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(w2 / sum), 0, wBytes, i * 16 + 8, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(w3 / sum), 0, wBytes, i * 16 + 12, 4);
            }
            var jBv = bb.AppendBufferView(jBytes, 34962);
            var wBv = bb.AppendBufferView(wBytes, 34962);
            return (bb.AddAccessor(jBv, 5123, vCount, "VEC4"), bb.AddAccessor(wBv, 5126, vCount, "VEC4"));
        }

        private static float Sanitize(float v, float fallback = 0f) =>
            float.IsNaN(v) || float.IsInfinity(v) ? fallback : v;

        private static string Fmt(float v, float fallback = 0f) =>
            Sanitize(v, fallback).ToString("0.######", CultureInfo.InvariantCulture);

        private static byte[] PadTo4(byte[] data, byte padByte)
        {
            var rem = data.Length % 4;
            if (rem == 0) return data;
            var padded = new byte[data.Length + (4 - rem)];
            Buffer.BlockCopy(data, 0, padded, 0, data.Length);
            for (var i = data.Length; i < padded.Length; i++) padded[i] = padByte;
            return padded;
        }
    }
}
