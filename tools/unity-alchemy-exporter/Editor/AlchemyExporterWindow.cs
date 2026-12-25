// SPDX-License-Identifier: MPL-2.0
// Unity Editor window for one-click Modular Avatar / NDMF -> Alchemy .glb export & diagnostics.

using UnityEditor;
using UnityEngine;

namespace Alchemy.AvatarExporter
{
    public sealed class AlchemyExporterWindow : EditorWindow
    {
        private GameObject _avatarRoot;
        private AlchemyDiagnosticReport _lastReport;
        private Vector2 _scrollPos;
        private string _lastOutputPath = string.Empty;

        [MenuItem("Tools/Alchemy/Export Avatar (.glb)")]
        public static void ShowWindow()
        {
            var window = GetWindow<AlchemyExporterWindow>("Alchemy Avatar Exporter");
            window.minSize = new Vector2(420, 320);
        }

        private void OnGUI()
        {
            EditorGUILayout.LabelField("Alchemy Avatar Exporter (Modular Avatar / NDMF)", EditorStyles.boldLabel);
            EditorGUILayout.HelpBox(
                "Modular Avatar / NDMF で組んだ VRChat アバターを Alchemy 用 .glb (ALCHEMY_avatar v1) へ書き出します。",
                MessageType.Info
            );

            _avatarRoot = (GameObject)EditorGUILayout.ObjectField(
                "Avatar Root",
                _avatarRoot,
                typeof(GameObject),
                true
            );

            using (new EditorGUI.DisabledScope(_avatarRoot == null))
            {
                if (GUILayout.Button("Export to Alchemy (.glb)", GUILayout.Height(32)))
                {
                    RunExport(_avatarRoot);
                }
            }

            if (!string.IsNullOrEmpty(_lastOutputPath))
            {
                EditorGUILayout.Space();
                EditorGUILayout.LabelField("Last Output:", _lastOutputPath, EditorStyles.miniLabel);
            }

            if (_lastReport != null)
            {
                EditorGUILayout.Space();
                EditorGUILayout.LabelField(
                    $"Diagnostic Report ({_lastReport.Entries.Count} entries)",
                    EditorStyles.boldLabel
                );
                _scrollPos = EditorGUILayout.BeginScrollView(_scrollPos);
                foreach (var entry in _lastReport.Entries)
                {
                    var msgType = entry.Severity == AlchemyDiagnosticSeverity.Error
                        ? MessageType.Error
                        : entry.Severity == AlchemyDiagnosticSeverity.Warning
                            ? MessageType.Warning
                            : MessageType.Info;
                    EditorGUILayout.HelpBox($"[{entry.Category}] {entry.Message}", msgType);
                }
                EditorGUILayout.EndScrollView();
            }
        }

        private void RunExport(GameObject avatarRoot)
        {
            var defaultName = $"{avatarRoot.name}.glb";
            var path = EditorUtility.SaveFilePanel("Export Alchemy Avatar", "", defaultName, "glb");
            if (string.IsNullOrEmpty(path)) return;

#if ALCHEMY_HAS_NDMF
            var clone = Object.Instantiate(avatarRoot);
            clone.name = avatarRoot.name;
            var exported = false;
            try
            {
                AlchemyNdmfPlugin.ResetExportState();
                AlchemyNdmfPlugin.PendingExportOutputPath = path;
                nadena.dev.ndmf.AvatarProcessor.ProcessAvatar(clone);
                _lastReport = AlchemyNdmfPlugin.LastExportReport ?? new AlchemyDiagnosticReport();
                exported = AlchemyNdmfPlugin.ExportSucceeded;
            }
            finally
            {
                AlchemyNdmfPlugin.PendingExportOutputPath = null;
                Object.DestroyImmediate(clone);
            }
            if (!exported)
            {
                EditorUtility.DisplayDialog(
                    "Alchemy Avatar Exporter",
                    "NDMF ビルド中にエクスポートフックが完了しませんでした。Console ログを確認してください。",
                    "OK"
                );
                return;
            }
#else
            var snapshot = AlchemyAvatarCollector.Collect(avatarRoot);
            _lastReport = snapshot.Diagnostics;
            AlchemyGlbWriter.WriteGlb(snapshot, path);
#endif
            _lastOutputPath = path;

            EditorUtility.DisplayDialog(
                "Alchemy Avatar Exporter",
                $"書き出しが完了しました:\n{path}\n\n診断件数: {_lastReport.Entries.Count}",
                "OK"
            );
        }
    }
}
