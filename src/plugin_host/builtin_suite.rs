//! Built-in Studio tool registry with metadata and capability flags.
//!
//! Describes both Rustudio's modular native Rust tools (each mapped to a
//! `BuiltinTool` toggle, including `BuiltinTool::UiEditor`) and the bundled
//! Luau/Vide Studio utility plugins.

use rustudio_core::rustudio_settings::{BuiltinTool, BuiltinToolChoices};

/// Capability flags declared by a built-in Studio tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToolCapabilities {
    /// Renders custom gizmos, handles, or overlays in the 3D/2D viewport.
    pub viewport_overlay: bool,
    /// Owns or opens a dockable panel or floating tool widget.
    pub dock_widget: bool,
    /// Exposes one or more ribbon / toolbar actions.
    pub ribbon_action: bool,
    /// Mutates the active `Document` (instances, properties, or terrain).
    pub modifies_document: bool,
    /// Reads or reacts to `Selection` changes.
    pub uses_selection: bool,
    /// Consumes viewport pointer/keyboard input when active.
    pub handles_pointer_input: bool,
}

impl ToolCapabilities {
    pub const fn empty() -> Self {
        Self {
            viewport_overlay: false,
            dock_widget: false,
            ribbon_action: false,
            modifies_document: false,
            uses_selection: false,
            handles_pointer_input: false,
        }
    }

    pub const fn with_viewport_overlay(mut self) -> Self {
        self.viewport_overlay = true;
        self
    }

    pub const fn with_dock_widget(mut self) -> Self {
        self.dock_widget = true;
        self
    }

    pub const fn with_ribbon_action(mut self) -> Self {
        self.ribbon_action = true;
        self
    }

    pub const fn with_modifies_document(mut self) -> Self {
        self.modifies_document = true;
        self
    }

    pub const fn with_uses_selection(mut self) -> Self {
        self.uses_selection = true;
        self
    }

    pub const fn with_pointer_input(mut self) -> Self {
        self.handles_pointer_input = true;
        self
    }
}

/// Implementation backend for a built-in suite entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinToolKind {
    /// Modular native Rust tool hosted by `NativePluginHost`.
    NativeRust,
    /// Bundled Luau/Vide plugin loaded from the suite plugins directory.
    BundledLuau,
}

/// Static metadata entry for a built-in Studio tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinToolDescriptor {
    /// Stable identifier (e.g. `rustudio_native_ui_editor` or `rustudio_TagEditor`).
    pub id: &'static str,
    /// Human-readable display label shown in Manage Plugins.
    pub display_name: &'static str,
    /// Short description of the tool's purpose.
    pub description: &'static str,
    /// Whether the tool is implemented in native Rust or bundled Luau.
    pub kind: BuiltinToolKind,
    /// Corresponding `BuiltinTool` override switch when this tool can be
    /// swapped between Rustudio's native implementation and Roblox's plugin.
    pub builtin_tool: Option<BuiltinTool>,
    /// Declared capability flags.
    pub capabilities: ToolCapabilities,
    /// Whether the tool is enabled by default when no user preference exists.
    pub default_enabled: bool,
}

/// Registry of Rustudio's modular native Rust built-in tools.
pub const NATIVE_TOOL_DESCRIPTORS: &[BuiltinToolDescriptor] = &[
    BuiltinToolDescriptor {
        id: "rustudio_native_toolbox",
        display_name: "Toolbox",
        description: "Browse and insert Creator Store models, decals, meshes, audio, and plugins",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::Toolbox),
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_terrain_editor",
        display_name: "Terrain Editor",
        description: "Sculpt, paint, generate, and edit voxel terrain directly in the viewport",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::TerrainEditor),
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_pointer_input(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_draggers",
        display_name: "Transform Draggers",
        description: "Select, move, scale, and rotate parts and models in the 3D viewport",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::Draggers),
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_view_selector",
        display_name: "View Selector",
        description: "Interactive orientation cube for snapping and orbiting the viewport camera",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::ViewSelector),
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_pointer_input(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_rig_builder",
        display_name: "Rig Builder",
        description: "Generate R6 and R15 character rigs ready for animation and testing",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::RigBuilder),
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_material_picker",
        display_name: "Material Picker",
        description: "Pick and apply built-in materials and MaterialVariants to selected parts",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::MaterialPicker),
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_animation_editor",
        display_name: "Animation Editor",
        description: "Author and preview keyframe animations for rigged characters and models",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::AnimationEditor),
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_native_ui_editor",
        display_name: "UI Editor",
        description: "Select, resize, align, and reposition ScreenGui elements directly on the canvas",
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(BuiltinTool::UiEditor),
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
        default_enabled: true,
    },
];

/// Registry of bundled Luau/Vide utility plugins shipped with Rustudio.
pub const BUNDLED_LUAU_DESCRIPTORS: &[BuiltinToolDescriptor] = &[
    BuiltinToolDescriptor {
        id: "rustudio_9SliceEditor",
        display_name: "9-Slice Editor",
        description: "Visual SliceCenter inset editor for ImageLabel and ImageButton (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_AlignmentTool",
        display_name: "Alignment Tool",
        description: "Align and distribute selected parts along X, Y, or Z axes (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_AudioDiscovery",
        display_name: "Audio Discovery",
        description: "Browse, preview, and insert audio assets in the place (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_CollisionGroups",
        display_name: "Collision Groups",
        description: "Create, rename, and configure PhysicsService collision group matrices (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_EventEmulator",
        display_name: "Event Emulator",
        description: "Emulate Lifecycle, Memory, and Input events during testing (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_FindInPlace",
        display_name: "Find In Place",
        description: "Search scripts and instance properties across the DataModel (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_ForceVisualizationControl",
        display_name: "Force Visualization Control",
        description: "Toggle constraint, weld, and force visualization overlays (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_LocalizationTools",
        display_name: "Localization Tools",
        description: "Inspect and edit LocalizationTable entries (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_MaterialManager",
        display_name: "Material Manager",
        description: "Create and assign custom MaterialVariants (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_ObjectBrowser",
        display_name: "Object Browser",
        description: "Browse Roblox class hierarchy, properties, methods, and events (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_PathEditor",
        display_name: "Path Editor",
        description: "Edit Path2D control points visually in the viewport (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_PivotEditor",
        display_name: "Pivot Editor",
        description: "Edit Model and BasePart PivotOffset transforms (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_PlayerEmulator",
        display_name: "Player Emulator",
        description: "Test localization, policies, and player settings (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_StyleEditor",
        display_name: "Style Editor",
        description: "Inspect and author StyleSheet rules and tokens (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_TagEditor",
        display_name: "Tag Editor",
        description: "Manage CollectionService tags on selected instances (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_TextureViewer",
        display_name: "Texture Viewer",
        description: "Inspect surface textures, decals, and MeshPart TextureIDs (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_uses_selection(),
        default_enabled: true,
    },
    BuiltinToolDescriptor {
        id: "rustudio_WindControl",
        display_name: "Wind Control",
        description: "Adjust Workspace.GlobalWind direction and speed visually (Luau / Vide)",
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities: ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
        default_enabled: true,
    },
];

/// Query facade over the static built-in tool catalogs.
pub struct BuiltinSuiteRegistry;

impl BuiltinSuiteRegistry {
    /// Returns all registered native Rust built-in tool descriptors.
    pub fn all_native() -> &'static [BuiltinToolDescriptor] {
        NATIVE_TOOL_DESCRIPTORS
    }

    /// Returns all known bundled Luau/Vide tool descriptors.
    pub fn all_bundled() -> &'static [BuiltinToolDescriptor] {
        BUNDLED_LUAU_DESCRIPTORS
    }

    /// Looks up a built-in tool descriptor by stable id across both catalogs.
    pub fn by_id(id: &str) -> Option<&'static BuiltinToolDescriptor> {
        NATIVE_TOOL_DESCRIPTORS
            .iter()
            .chain(BUNDLED_LUAU_DESCRIPTORS.iter())
            .find(|desc| desc.id == id)
    }

    /// Looks up the native tool descriptor associated with a `BuiltinTool`.
    pub fn for_builtin_tool(tool: BuiltinTool) -> Option<&'static BuiltinToolDescriptor> {
        NATIVE_TOOL_DESCRIPTORS
            .iter()
            .find(|desc| desc.builtin_tool == Some(tool))
    }

    /// Returns whether the native implementation for `tool` should be active
    /// given the latched `BuiltinToolChoices`.
    pub fn is_native_active(tool: BuiltinTool, choices: BuiltinToolChoices) -> bool {
        choices.use_native(tool)
    }

    /// Formats a bundled Luau plugin stem into a readable display name.
    pub fn pretty_bundled_name(stem: &str) -> String {
        let lookup_id = format!("rustudio_{stem}");
        if let Some(desc) = Self::by_id(&lookup_id) {
            return desc.display_name.to_string();
        }
        let mut out = String::with_capacity(stem.len() + 4);
        for (idx, ch) in stem.chars().enumerate() {
            if idx > 0 && ch.is_uppercase() {
                out.push(' ');
            }
            out.push(ch);
        }
        out
    }

    /// Resolves a description for a bundled Luau plugin id, falling back to
    /// a generic label using its filename when not in the static catalog.
    pub fn bundled_description(id: &str, path: &std::path::Path) -> String {
        if let Some(desc) = Self::by_id(id) {
            return desc.description.to_string();
        }
        let fname = path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("Bundled Luau / Vide plugin ({fname})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_builtin_tool_has_unique_native_descriptor() {
        let mut seen = HashSet::new();
        for tool in BuiltinTool::ALL {
            let desc = BuiltinSuiteRegistry::for_builtin_tool(tool)
                .unwrap_or_else(|| panic!("missing native descriptor for {tool:?}"));
            assert_eq!(desc.kind, BuiltinToolKind::NativeRust);
            assert!(seen.insert(desc.id), "duplicate descriptor id {}", desc.id);
        }
        let ui_editor = BuiltinSuiteRegistry::for_builtin_tool(BuiltinTool::UiEditor).unwrap();
        assert_eq!(ui_editor.id, "rustudio_native_ui_editor");
        assert!(ui_editor.capabilities.viewport_overlay);
        assert!(ui_editor.capabilities.handles_pointer_input);
    }

    #[test]
    fn bundled_descriptions_and_names_resolve_cleanly() {
        assert_eq!(BuiltinSuiteRegistry::pretty_bundled_name("9SliceEditor"), "9-Slice Editor");
        assert_eq!(BuiltinSuiteRegistry::pretty_bundled_name("CustomTool"), "Custom Tool");
        let fallback = BuiltinSuiteRegistry::bundled_description("rustudio_CustomTool", std::path::Path::new("CustomTool.luau"));
        assert!(fallback.contains("CustomTool.luau"));
    }
}
