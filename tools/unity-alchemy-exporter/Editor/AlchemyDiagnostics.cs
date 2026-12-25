// SPDX-License-Identifier: MPL-2.0
// Diagnostics collector for unsupported Unity / VRChat features during Alchemy avatar export.

using System;
using System.Collections.Generic;

namespace Alchemy.AvatarExporter
{
    public enum AlchemyDiagnosticSeverity
    {
        Info,
        Warning,
        Error,
    }

    [Serializable]
    public sealed class AlchemyDiagnosticEntry
    {
        public AlchemyDiagnosticSeverity Severity;
        public string Category;
        public string Message;

        public AlchemyDiagnosticEntry(AlchemyDiagnosticSeverity severity, string category, string message)
        {
            Severity = severity;
            Category = category ?? "General";
            Message = message ?? string.Empty;
        }
    }

    /// <summary>
    /// Bounded diagnostic report collected during Modular Avatar / NDMF export.
    /// Unsupported features (Fur, Refraction, Gem, AudioLink, custom shaders, complex Constraints)
    /// are recorded here so export never crashes and always falls back safely.
    /// </summary>
    public sealed class AlchemyDiagnosticReport
    {
        public const int MaxEntries = 256;

        private readonly List<AlchemyDiagnosticEntry> _entries = new List<AlchemyDiagnosticEntry>();
        public IReadOnlyList<AlchemyDiagnosticEntry> Entries => _entries;
        public bool Truncated { get; private set; }

        public void AddInfo(string category, string message)
        {
            Add(AlchemyDiagnosticSeverity.Info, category, message);
        }

        public void AddWarning(string category, string message)
        {
            Add(AlchemyDiagnosticSeverity.Warning, category, message);
        }

        public void AddError(string category, string message)
        {
            Add(AlchemyDiagnosticSeverity.Error, category, message);
        }

        private void Add(AlchemyDiagnosticSeverity severity, string category, string message)
        {
            if (_entries.Count >= MaxEntries)
            {
                Truncated = true;
                return;
            }
            _entries.Add(new AlchemyDiagnosticEntry(severity, category, message));
        }

        public List<string> ToExporterWarnings()
        {
            var result = new List<string>();
            foreach (var entry in _entries)
            {
                if (entry.Severity == AlchemyDiagnosticSeverity.Warning ||
                    entry.Severity == AlchemyDiagnosticSeverity.Error)
                {
                    result.Add($"[{entry.Category}] {entry.Message}");
                }
            }
            return result;
        }
    }
}
