// SPDX-License-Identifier: MPL-2.0
// NDMF (Non-Destructive Modular Framework) post-build hook for Modular Avatar / AAO compatibility.

#if ALCHEMY_HAS_NDMF
using nadena.dev.ndmf;
using UnityEngine;

[assembly: ExportsPlugin(typeof(Alchemy.AvatarExporter.AlchemyNdmfPlugin))]

namespace Alchemy.AvatarExporter
{
    /// <summary>
    /// Runs after Modular Avatar and other NDMF plugins (e.g. AAO) finish merging armatures,
    /// optimizing meshes, and synthesizing Expression menus.
    /// </summary>
    public sealed class AlchemyNdmfPlugin : Plugin<AlchemyNdmfPlugin>
    {
        public override string QualifiedName => "com.vralchemy.unity-alchemy-exporter";
        public override string DisplayName => "Alchemy Avatar Exporter";

        internal static string PendingExportOutputPath { get; set; }
        internal static AlchemyDiagnosticReport LastExportReport { get; private set; }
        internal static bool ExportSucceeded { get; private set; }

        internal static void ResetExportState()
        {
            PendingExportOutputPath = null;
            LastExportReport = null;
            ExportSucceeded = false;
        }

        protected override void Configure()
        {
            InPhase(BuildPhase.Optimizing).Run("Export Alchemy Avatar Snapshot", ctx =>
            {
                if (string.IsNullOrEmpty(PendingExportOutputPath)) return;
                var outputPath = PendingExportOutputPath;
                PendingExportOutputPath = null;

                var snapshot = AlchemyAvatarCollector.Collect(ctx.AvatarRootObject);
                LastExportReport = snapshot.Diagnostics;
                AlchemyGlbWriter.WriteGlb(snapshot, outputPath);
                ExportSucceeded = true;
                Debug.Log($"[Alchemy] Exported NDMF-built avatar to {outputPath} (warnings: {snapshot.Diagnostics.Entries.Count})");
            });
        }
    }
}
#endif
