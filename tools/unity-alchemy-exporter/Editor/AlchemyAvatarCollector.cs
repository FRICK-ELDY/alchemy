// SPDX-License-Identifier: MPL-2.0
// Collects 55 Humanoid bones, SkinnedMeshes, lilToon properties, VRC PhysBones, and MA Expressions
// from a Modular Avatar / NDMF post-build avatar root GameObject.

using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEngine;

namespace Alchemy.AvatarExporter
{
    public sealed class AlchemyExportSnapshot
    {
        public GameObject AvatarRoot;
        public readonly List<Transform> Nodes = new List<Transform>();
        public readonly Dictionary<Transform, int> NodeIndices = new Dictionary<Transform, int>();
        public readonly List<SkinnedMeshRenderer> SkinnedRenderers = new List<SkinnedMeshRenderer>();
        public readonly List<Material> Materials = new List<Material>();
        public readonly Dictionary<Material, int> MaterialIndices = new Dictionary<Material, int>();
        public readonly AlchemyAvatarExtensionData Extension = new AlchemyAvatarExtensionData();
        public readonly AlchemyDiagnosticReport Diagnostics = new AlchemyDiagnosticReport();
    }

    public static class AlchemyAvatarCollector
    {
        private static readonly (HumanBodyBones UnityBone, string VrmName)[] HumanoidTable =
        {
            (HumanBodyBones.Hips, "hips"), (HumanBodyBones.Spine, "spine"),
            (HumanBodyBones.Chest, "chest"), (HumanBodyBones.UpperChest, "upperChest"),
            (HumanBodyBones.Neck, "neck"), (HumanBodyBones.Head, "head"),
            (HumanBodyBones.LeftEye, "leftEye"), (HumanBodyBones.RightEye, "rightEye"),
            (HumanBodyBones.Jaw, "jaw"),
            (HumanBodyBones.LeftShoulder, "leftShoulder"), (HumanBodyBones.LeftUpperArm, "leftUpperArm"),
            (HumanBodyBones.LeftLowerArm, "leftLowerArm"), (HumanBodyBones.LeftHand, "leftHand"),
            (HumanBodyBones.RightShoulder, "rightShoulder"), (HumanBodyBones.RightUpperArm, "rightUpperArm"),
            (HumanBodyBones.RightLowerArm, "rightLowerArm"), (HumanBodyBones.RightHand, "rightHand"),
            (HumanBodyBones.LeftUpperLeg, "leftUpperLeg"), (HumanBodyBones.LeftLowerLeg, "leftLowerLeg"),
            (HumanBodyBones.LeftFoot, "leftFoot"), (HumanBodyBones.LeftToes, "leftToes"),
            (HumanBodyBones.RightUpperLeg, "rightUpperLeg"), (HumanBodyBones.RightLowerLeg, "rightLowerLeg"),
            (HumanBodyBones.RightFoot, "rightFoot"), (HumanBodyBones.RightToes, "rightToes"),
            (HumanBodyBones.LeftThumbProximal, "leftThumbMetacarpal"),
            (HumanBodyBones.LeftThumbIntermediate, "leftThumbProximal"),
            (HumanBodyBones.LeftThumbDistal, "leftThumbDistal"),
            (HumanBodyBones.LeftIndexProximal, "leftIndexProximal"),
            (HumanBodyBones.LeftIndexIntermediate, "leftIndexIntermediate"),
            (HumanBodyBones.LeftIndexDistal, "leftIndexDistal"),
            (HumanBodyBones.LeftMiddleProximal, "leftMiddleProximal"),
            (HumanBodyBones.LeftMiddleIntermediate, "leftMiddleIntermediate"),
            (HumanBodyBones.LeftMiddleDistal, "leftMiddleDistal"),
            (HumanBodyBones.LeftRingProximal, "leftRingProximal"),
            (HumanBodyBones.LeftRingIntermediate, "leftRingIntermediate"),
            (HumanBodyBones.LeftRingDistal, "leftRingDistal"),
            (HumanBodyBones.LeftLittleProximal, "leftLittleProximal"),
            (HumanBodyBones.LeftLittleIntermediate, "leftLittleIntermediate"),
            (HumanBodyBones.LeftLittleDistal, "leftLittleDistal"),
            (HumanBodyBones.RightThumbProximal, "rightThumbMetacarpal"),
            (HumanBodyBones.RightThumbIntermediate, "rightThumbProximal"),
            (HumanBodyBones.RightThumbDistal, "rightThumbDistal"),
            (HumanBodyBones.RightIndexProximal, "rightIndexProximal"),
            (HumanBodyBones.RightIndexIntermediate, "rightIndexIntermediate"),
            (HumanBodyBones.RightIndexDistal, "rightIndexDistal"),
            (HumanBodyBones.RightMiddleProximal, "rightMiddleProximal"),
            (HumanBodyBones.RightMiddleIntermediate, "rightMiddleIntermediate"),
            (HumanBodyBones.RightMiddleDistal, "rightMiddleDistal"),
            (HumanBodyBones.RightRingProximal, "rightRingProximal"),
            (HumanBodyBones.RightRingIntermediate, "rightRingIntermediate"),
            (HumanBodyBones.RightRingDistal, "rightRingDistal"),
            (HumanBodyBones.RightLittleProximal, "rightLittleProximal"),
            (HumanBodyBones.RightLittleIntermediate, "rightLittleIntermediate"),
            (HumanBodyBones.RightLittleDistal, "rightLittleDistal"),
        };

        private static readonly string[] LilToonFloatProps =
        {
            "_UseShadow", "_ShadowBorder", "_ShadowBlur", "_UseRim", "_RimBorder", "_RimBlur",
            "_UseMatCap", "_MatCapBlendMode", "_UseEmission", "_UseOutline", "_OutlineWidth",
            "_AsUnlit", "_Cutoff", "_Cull",
        };

        private static readonly string[] LilToonColorProps =
        {
            "_Color", "_ShadowColor", "_Shadow2ndColor", "_RimColor", "_EmissionColor", "_OutlineColor",
        };

        private static readonly string[] UnsupportedLilToonToggleProps =
        {
            "_UseFur", "_UseRefraction", "_UseGem", "_UseAudioLink",
        };

        public static AlchemyExportSnapshot Collect(GameObject avatarRoot)
        {
            var snap = new AlchemyExportSnapshot { AvatarRoot = avatarRoot };
            snap.Extension.Title = avatarRoot.name;

            CollectNodes(avatarRoot.transform, snap);
            CollectHumanoid(avatarRoot, snap);
            CollectRenderersAndMaterials(avatarRoot, snap);
            CollectPhysBonesViaReflection(avatarRoot, snap);
            CollectModularAvatarExpressions(avatarRoot, snap);
            CheckUnsupportedComponents(avatarRoot, snap);

            snap.Extension.ExporterWarnings.AddRange(snap.Diagnostics.ToExporterWarnings());
            return snap;
        }

        private static void CollectNodes(Transform root, AlchemyExportSnapshot snap)
        {
            var stack = new Stack<Transform>();
            stack.Push(root);
            while (stack.Count > 0)
            {
                var t = stack.Pop();
                if (snap.NodeIndices.ContainsKey(t)) continue;
                snap.NodeIndices[t] = snap.Nodes.Count;
                snap.Nodes.Add(t);
                for (var i = t.childCount - 1; i >= 0; i--) stack.Push(t.GetChild(i));
            }
        }

        private static void CollectHumanoid(GameObject avatarRoot, AlchemyExportSnapshot snap)
        {
            var animator = avatarRoot.GetComponent<Animator>();
            if (animator == null || !animator.isHuman)
            {
                snap.Diagnostics.AddError("Humanoid", "Animator with a valid Humanoid Avatar is required.");
                return;
            }

            foreach (var (unityBone, vrmName) in HumanoidTable)
            {
                var boneTransform = animator.GetBoneTransform(unityBone);
                if (boneTransform != null && snap.NodeIndices.TryGetValue(boneTransform, out var idx))
                {
                    snap.Extension.HumanBones[vrmName] = idx;
                }
            }

            var head = animator.GetBoneTransform(HumanBodyBones.Head);
            if (head != null)
            {
                snap.Extension.EyeHeightMeters = Mathf.Clamp(
                    head.position.y - avatarRoot.transform.position.y + 0.08f,
                    0.2f,
                    3.0f
                );
            }
        }

        private static void CollectRenderersAndMaterials(GameObject avatarRoot, AlchemyExportSnapshot snap)
        {
            var renderers = avatarRoot.GetComponentsInChildren<SkinnedMeshRenderer>(false);
            foreach (var smr in renderers)
            {
                if (smr.sharedMesh == null) continue;
                snap.SkinnedRenderers.Add(smr);
                foreach (var mat in smr.sharedMaterials)
                {
                    if (mat == null || snap.MaterialIndices.ContainsKey(mat)) continue;
                    var matIdx = snap.Materials.Count;
                    snap.MaterialIndices[mat] = matIdx;
                    snap.Materials.Add(mat);
                    ExtractMaterialMetadata(mat, matIdx, snap);
                }
            }
        }

        private static void ExtractMaterialMetadata(Material mat, int matIdx, AlchemyExportSnapshot snap)
        {
            var shaderName = mat.shader != null ? mat.shader.name : string.Empty;
            if (!shaderName.Contains("lilToon", StringComparison.OrdinalIgnoreCase))
            {
                snap.Diagnostics.AddWarning(
                    "Shader",
                    $"Material '{mat.name}' uses unsupported shader '{shaderName}'. Falling back to standard glTF PBR."
                );
                return;
            }

            var props = new Dictionary<string, object>();
            foreach (var key in LilToonFloatProps)
            {
                if (mat.HasProperty(key)) props[key] = mat.GetFloat(key);
            }
            foreach (var key in LilToonColorProps)
            {
                if (mat.HasProperty(key))
                {
                    var c = mat.GetColor(key);
                    props[key] = new[] { c.r, c.g, c.b, c.a };
                }
            }
            foreach (var unsupported in UnsupportedLilToonToggleProps)
            {
                if (mat.HasProperty(unsupported) && mat.GetFloat(unsupported) > 0.5f)
                {
                    snap.Diagnostics.AddWarning(
                        "lilToon",
                        $"Material '{mat.name}': '{unsupported}' is not supported in Alchemy and will be safely ignored."
                    );
                }
            }

            snap.Extension.LilToonMaterials[matIdx] = new Dictionary<string, object>
            {
                ["name"] = mat.name,
                ["properties"] = props,
            };
        }

        private static void CollectPhysBonesViaReflection(GameObject avatarRoot, AlchemyExportSnapshot snap)
        {
            var components = avatarRoot.GetComponentsInChildren<Component>(false);
            foreach (var comp in components)
            {
                if (comp == null || comp.GetType().Name != "VRCPhysBone") continue;
                var rootTransform = ReadFieldOrProp<Transform>(comp, "rootTransform") ?? comp.transform;
                if (!snap.NodeIndices.TryGetValue(rootTransform, out var rootNodeIdx)) continue;

                var pull = ReadFieldOrProp<float>(comp, "pull", 0.2f);
                var spring = ReadFieldOrProp<float>(comp, "spring", 0.2f);
                var gravity = ReadFieldOrProp<float>(comp, "gravity", 0.0f);
                var maxAngle = ReadFieldOrProp<float>(comp, "maxAngleX", 45.0f);

                var chain = new AlchemySecondaryChainData
                {
                    Name = $"{comp.gameObject.name}_PhysBone",
                    RootNode = rootNodeIdx,
                    AnchorKind = ResolvePhysBoneAnchorKind(rootTransform, snap),
                    Stiffness = Mathf.Clamp(pull * 4.0f, 0.0f, 4.0f),
                    Damping = Mathf.Clamp(1.0f - spring, 0.0f, 1.0f),
                    Gravity = Mathf.Clamp(Mathf.Abs(gravity), 0.0f, 4.0f),
                    LimitAngle = Mathf.Clamp(maxAngle, 0.0f, 180.0f),
                };
                CollectChainNodes(rootTransform, snap, chain.Nodes);
                snap.Extension.SecondaryChains.Add(chain);
            }
        }

        private static void CollectModularAvatarExpressions(GameObject avatarRoot, AlchemyExportSnapshot snap)
        {
            var nextId = 1;
            var components = avatarRoot.GetComponentsInChildren<Component>(true);
            foreach (var comp in components)
            {
                if (snap.Extension.Expressions.Count >= 32) break;
                if (comp == null) continue;
                if (comp.GetType().Name != "ModularAvatarMenuItem") continue;

                var itemName = comp.gameObject.name;
                var toggle = new AlchemyExpressionToggleData
                {
                    Id = nextId++,
                    Name = itemName,
                    DefaultActive = ReadFieldOrProp<bool>(comp, "isDefault", false),
                };

                // Bind matching BlendShape target by name if present on any SkinnedMeshRenderer.
                foreach (var smr in snap.SkinnedRenderers)
                {
                    var mesh = smr.sharedMesh;
                    if (mesh == null) continue;
                    var shapeIdx = mesh.GetBlendShapeIndex(itemName);
                    if (shapeIdx >= 0)
                    {
                        toggle.MorphBindings.Add(new AlchemyMorphBindingData
                        {
                            TargetName = mesh.GetBlendShapeName(shapeIdx),
                            Weight = 1.0f,
                        });
                        break;
                    }
                }
                snap.Extension.Expressions.Add(toggle);
            }
        }

        private static string ResolvePhysBoneAnchorKind(Transform rootTransform, AlchemyExportSnapshot snap)
        {
            var cur = rootTransform.parent;
            var steps = 0;
            while (cur != null && steps < 64)
            {
                if (snap.NodeIndices.TryGetValue(cur, out var nodeIdx))
                {
                    foreach (var kv in snap.Extension.HumanBones)
                    {
                        if (kv.Value != nodeIdx) continue;
                        if (kv.Key == "head" || kv.Key == "neck") return "head";
                        if (kv.Key.StartsWith("leftHand", StringComparison.Ordinal) ||
                            kv.Key.StartsWith("leftLowerArm", StringComparison.Ordinal)) return "left_hand";
                        if (kv.Key.StartsWith("rightHand", StringComparison.Ordinal) ||
                            kv.Key.StartsWith("rightLowerArm", StringComparison.Ordinal)) return "right_hand";
                        return "root";
                    }
                }
                cur = cur.parent;
                steps++;
            }
            return "root";
        }

        private static void CollectChainNodes(Transform root, AlchemyExportSnapshot snap, List<int> outNodes)
        {
            var stack = new Stack<Transform>();
            stack.Push(root);
            while (stack.Count > 0 && outNodes.Count < 32)
            {
                var t = stack.Pop();
                if (snap.NodeIndices.TryGetValue(t, out var idx)) outNodes.Add(idx);
                for (var i = t.childCount - 1; i >= 0; i--) stack.Push(t.GetChild(i));
            }
        }

        private static void CheckUnsupportedComponents(GameObject avatarRoot, AlchemyExportSnapshot snap)
        {
            var components = avatarRoot.GetComponentsInChildren<Component>(false);
            foreach (var comp in components)
            {
                if (comp == null) continue;
                var name = comp.GetType().Name;
                if (name.Contains("Contact", StringComparison.OrdinalIgnoreCase) ||
                    name.Contains("Constraint", StringComparison.OrdinalIgnoreCase))
                {
                    snap.Diagnostics.AddWarning(
                        "Component",
                        $"Component '{name}' on '{comp.gameObject.name}' is not supported and was skipped safely."
                    );
                }
            }
        }

        private static T ReadFieldOrProp<T>(object target, string memberName, T fallback = default)
        {
            var type = target.GetType();
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            var field = type.GetField(memberName, flags);
            if (field != null && field.GetValue(target) is T fv) return fv;
            var prop = type.GetProperty(memberName, flags);
            if (prop != null && prop.CanRead && prop.GetValue(target) is T pv) return pv;
            return fallback;
        }
    }
}
