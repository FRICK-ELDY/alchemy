// SPDX-License-Identifier: MPL-2.0
// ALCHEMY_avatar v1 glTF extension data contract (synchronized with client/client-core/src/avatar_import/).

using System.Collections.Generic;
using System.Globalization;
using System.Text;

namespace Alchemy.AvatarExporter
{
    public sealed class AlchemySecondaryChainData
    {
        public string Name = string.Empty;
        public int RootNode;
        public string AnchorKind = "root";
        public readonly List<int> Nodes = new List<int>();
        public float Stiffness = 1.0f;
        public float Damping = 0.4f;
        public float Gravity = 0.0f;
        public float[] GravityDir = new[] { 0.0f, -1.0f, 0.0f };
        public float LimitAngle = 90.0f;
    }

    public sealed class AlchemyMorphBindingData
    {
        public string TargetName = string.Empty;
        public float Weight = 1.0f;
    }

    public sealed class AlchemySubmeshToggleData
    {
        public int SubmeshIndex;
        public bool Visible;
    }

    public sealed class AlchemyExpressionToggleData
    {
        public int Id;
        public string Name = string.Empty;
        public int? ExclusiveGroup;
        public bool DefaultActive;
        public string OverrideBlink = "none";
        public string OverrideMouth = "none";
        public readonly List<AlchemyMorphBindingData> MorphBindings = new List<AlchemyMorphBindingData>();
        public readonly List<AlchemySubmeshToggleData> SubmeshToggles = new List<AlchemySubmeshToggleData>();
    }

    /// <summary>
    /// Deterministic serializer for the <c>ALCHEMY_avatar</c> v1 glTF extension JSON object.
    /// </summary>
    public sealed class AlchemyAvatarExtensionData
    {
        public const int SchemaVersion = 1;

        public string Title = string.Empty;
        public float EyeHeightMeters = 1.5f;
        public readonly SortedDictionary<string, int> HumanBones = new SortedDictionary<string, int>();
        public readonly SortedDictionary<int, Dictionary<string, object>> LilToonMaterials =
            new SortedDictionary<int, Dictionary<string, object>>();
        public readonly List<AlchemySecondaryChainData> SecondaryChains = new List<AlchemySecondaryChainData>();
        public readonly List<AlchemyExpressionToggleData> Expressions = new List<AlchemyExpressionToggleData>();
        public readonly List<string> ExporterWarnings = new List<string>();

        public string ToJson()
        {
            var sb = new StringBuilder(4096);
            sb.Append('{');
            sb.Append("\"schema_version\":").Append(SchemaVersion);
            if (!string.IsNullOrEmpty(Title))
            {
                sb.Append(",\"title\":");
                AppendJsonString(sb, Title);
            }

            sb.Append(",\"humanoid\":{\"eye_height_m\":");
            AppendFloat(sb, ClampFinite(EyeHeightMeters, 0.2f, 3.0f, 1.5f));
            sb.Append(",\"humanBones\":{");
            var first = true;
            foreach (var kv in HumanBones)
            {
                if (!first) sb.Append(',');
                first = false;
                AppendJsonString(sb, kv.Key);
                sb.Append(':').Append(kv.Value);
            }
            sb.Append("}}");

            sb.Append(",\"liltoon_materials\":{");
            first = true;
            foreach (var kv in LilToonMaterials)
            {
                if (!first) sb.Append(',');
                first = false;
                AppendJsonString(sb, kv.Key.ToString(CultureInfo.InvariantCulture));
                sb.Append(':');
                AppendObjectMap(sb, kv.Value);
            }
            sb.Append('}');

            sb.Append(",\"secondary_chains\":[");
            for (var i = 0; i < SecondaryChains.Count; i++)
            {
                if (i > 0) sb.Append(',');
                AppendSecondaryChain(sb, SecondaryChains[i]);
            }
            sb.Append(']');

            sb.Append(",\"expressions\":[");
            for (var i = 0; i < Expressions.Count; i++)
            {
                if (i > 0) sb.Append(',');
                AppendExpression(sb, Expressions[i]);
            }
            sb.Append(']');

            sb.Append(",\"exporter_warnings\":[");
            for (var i = 0; i < ExporterWarnings.Count; i++)
            {
                if (i > 0) sb.Append(',');
                AppendJsonString(sb, ExporterWarnings[i]);
            }
            sb.Append("]}");
            return sb.ToString();
        }

        private static void AppendSecondaryChain(StringBuilder sb, AlchemySecondaryChainData c)
        {
            sb.Append("{\"name\":");
            AppendJsonString(sb, c.Name);
            sb.Append(",\"root_node\":").Append(c.RootNode);
            sb.Append(",\"anchor_kind\":");
            AppendJsonString(sb, c.AnchorKind);
            sb.Append(",\"nodes\":[");
            for (var i = 0; i < c.Nodes.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append(c.Nodes[i]);
            }
            sb.Append("],\"stiffness\":");
            AppendFloat(sb, ClampFinite(c.Stiffness, 0.0f, 4.0f, 1.0f));
            sb.Append(",\"damping\":");
            AppendFloat(sb, ClampFinite(c.Damping, 0.0f, 1.0f, 0.4f));
            sb.Append(",\"gravity\":");
            AppendFloat(sb, ClampFinite(c.Gravity, 0.0f, 4.0f, 0.0f));
            sb.Append(",\"gravity_dir\":[");
            AppendFloat(sb, c.GravityDir != null && c.GravityDir.Length == 3 ? ClampFinite(c.GravityDir[0], -1.0f, 1.0f, 0.0f) : 0.0f);
            sb.Append(',');
            AppendFloat(sb, c.GravityDir != null && c.GravityDir.Length == 3 ? ClampFinite(c.GravityDir[1], -1.0f, 1.0f, -1.0f) : -1.0f);
            sb.Append(',');
            AppendFloat(sb, c.GravityDir != null && c.GravityDir.Length == 3 ? ClampFinite(c.GravityDir[2], -1.0f, 1.0f, 0.0f) : 0.0f);
            sb.Append("],\"limit_angle\":");
            AppendFloat(sb, ClampFinite(c.LimitAngle, 0.0f, 180.0f, 90.0f));
            sb.Append('}');
        }

        private static void AppendExpression(StringBuilder sb, AlchemyExpressionToggleData e)
        {
            sb.Append("{\"id\":").Append(e.Id);
            sb.Append(",\"name\":");
            AppendJsonString(sb, e.Name);
            sb.Append(",\"exclusive_group\":");
            if (e.ExclusiveGroup.HasValue) sb.Append(e.ExclusiveGroup.Value);
            else sb.Append("null");
            sb.Append(",\"default_active\":").Append(e.DefaultActive ? "true" : "false");
            sb.Append(",\"override_blink\":");
            AppendJsonString(sb, e.OverrideBlink);
            sb.Append(",\"override_mouth\":");
            AppendJsonString(sb, e.OverrideMouth);
            sb.Append(",\"morph_bindings\":[");
            for (var i = 0; i < e.MorphBindings.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append("{\"target_name\":");
                AppendJsonString(sb, e.MorphBindings[i].TargetName);
                sb.Append(",\"weight\":");
                AppendFloat(sb, ClampFinite(e.MorphBindings[i].Weight, 0.0f, 1.0f, 1.0f));
                sb.Append('}');
            }
            sb.Append("],\"submesh_toggles\":[");
            for (var i = 0; i < e.SubmeshToggles.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append("{\"submesh_index\":").Append(e.SubmeshToggles[i].SubmeshIndex);
                sb.Append(",\"visible\":").Append(e.SubmeshToggles[i].Visible ? "true" : "false");
                sb.Append('}');
            }
            sb.Append("]}");
        }

        private static void AppendObjectMap(StringBuilder sb, Dictionary<string, object> map)
        {
            sb.Append('{');
            var first = true;
            foreach (var kv in map)
            {
                if (!first) sb.Append(',');
                first = false;
                AppendJsonString(sb, kv.Key);
                sb.Append(':');
                AppendDynamicValue(sb, kv.Value);
            }
            sb.Append('}');
        }

        private static void AppendDynamicValue(StringBuilder sb, object val)
        {
            switch (val)
            {
                case null:
                    sb.Append("null");
                    break;
                case bool b:
                    sb.Append(b ? "true" : "false");
                    break;
                case int i:
                    sb.Append(i.ToString(CultureInfo.InvariantCulture));
                    break;
                case float f:
                    AppendFloat(sb, float.IsNaN(f) || float.IsInfinity(f) ? 0.0f : f);
                    break;
                case string s:
                    AppendJsonString(sb, s);
                    break;
                case float[] arr:
                    sb.Append('[');
                    for (var idx = 0; idx < arr.Length; idx++)
                    {
                        if (idx > 0) sb.Append(',');
                        AppendFloat(sb, float.IsNaN(arr[idx]) || float.IsInfinity(arr[idx]) ? 0.0f : arr[idx]);
                    }
                    sb.Append(']');
                    break;
                case Dictionary<string, object> nested:
                    AppendObjectMap(sb, nested);
                    break;
                default:
                    AppendJsonString(sb, val.ToString());
                    break;
            }
        }

        private static float ClampFinite(float v, float min, float max, float fallback)
        {
            if (float.IsNaN(v) || float.IsInfinity(v)) return fallback;
            if (v < min) return min;
            if (v > max) return max;
            return v;
        }

        private static void AppendFloat(StringBuilder sb, float v)
        {
            sb.Append(v.ToString("0.######", CultureInfo.InvariantCulture));
        }

        public static void AppendJsonString(StringBuilder sb, string s)
        {
            sb.Append('"');
            if (!string.IsNullOrEmpty(s))
            {
                foreach (var ch in s)
                {
                    switch (ch)
                    {
                        case '"': sb.Append("\\\""); break;
                        case '\\': sb.Append("\\\\"); break;
                        case '\n': sb.Append("\\n"); break;
                        case '\r': sb.Append("\\r"); break;
                        case '\t': sb.Append("\\t"); break;
                        default:
                            if (ch < 0x20) sb.Append("\\u").Append(((int)ch).ToString("x4", CultureInfo.InvariantCulture));
                            else sb.Append(ch);
                            break;
                    }
                }
            }
            sb.Append('"');
        }
    }
}
