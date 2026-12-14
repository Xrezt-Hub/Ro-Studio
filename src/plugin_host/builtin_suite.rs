//! Static registry of RoStudio's built-in tools and bundled Luau utilities.
//!
//! Each entry declares its stable identifier, user-facing label, backend kind,
//! optional `BuiltinTool` override handle, and viewport/editor capability flags.

use std::path::Path;

use rostudio_core::rostudio_settings::{BuiltinTool, BuiltinToolChoices};

// ---------------------------------------------------------------------------
// Capability flags
// ---------------------------------------------------------------------------

/// Declares which editor surfaces and interactions a built-in tool participates in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToolCapabilities {
    /// Draws gizmos, selection bounds, or overlays onto the 2D/3D viewport.
    pub viewport_overlay: bool,
    /// Provides a dockable pane or floating tool window.
    pub dock_widget: bool,
    /// Contributes one or more buttons or controls to the Studio ribbon.
    pub ribbon_action: bool,
    /// Mutates the active `Document` (instances, properties, or terrain voxels).
    pub modifies_document: bool,
    /// Observes or acts upon the current `Selection`.
    pub uses_selection: bool,
    /// Intercepts viewport pointer or keyboard input while engaged.
    pub handles_pointer_input: bool,
}

impl ToolCapabilities {
    /// Returns a capability set with every flag cleared.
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

// ---------------------------------------------------------------------------
// Descriptor schema
// ---------------------------------------------------------------------------

/// Execution backend for an entry in the Built-in Suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinToolKind {
    /// Compiled Rust tool managed through `NativePluginHost`.
    NativeRust,
    /// Bundled Luau/Vide script loaded from the shipped suite directory.
    BundledLuau,
}

/// Immutable metadata record for a built-in Studio tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinToolDescriptor {
    /// Stable identifier (e.g. `rostudio_native_ui_editor` or `rostudio_TagEditor`).
    pub id: &'static str,
    /// Label rendered in the Manage Plugins / Built-in Suite UI.
    pub display_name: &'static str,
    /// Concise summary shown alongside the tool entry.
    pub description: &'static str,
    /// Runtime backend powering this tool.
    pub kind: BuiltinToolKind,
    /// Optional toggle linking a native tool to its swappable `BuiltinTool` slot.
    pub builtin_tool: Option<BuiltinTool>,
    /// Editor capabilities declared by this tool.
    pub capabilities: ToolCapabilities,
    /// Default activation state prior to any saved user preference.
    pub default_enabled: bool,
}

const fn native_descriptor(
    id: &'static str,
    display_name: &'static str,
    description: &'static str,
    tool: BuiltinTool,
    capabilities: ToolCapabilities,
) -> BuiltinToolDescriptor {
    BuiltinToolDescriptor {
        id,
        display_name,
        description,
        kind: BuiltinToolKind::NativeRust,
        builtin_tool: Some(tool),
        capabilities,
        default_enabled: true,
    }
}

const fn bundled_descriptor(
    id: &'static str,
    display_name: &'static str,
    description: &'static str,
    capabilities: ToolCapabilities,
) -> BuiltinToolDescriptor {
    BuiltinToolDescriptor {
        id,
        display_name,
        description,
        kind: BuiltinToolKind::BundledLuau,
        builtin_tool: None,
        capabilities,
        default_enabled: true,
    }
}

// ---------------------------------------------------------------------------
// Static catalogs
// ---------------------------------------------------------------------------

/// Catalog of RoStudio's compiled native Rust Studio tools.
pub const NATIVE_TOOL_DESCRIPTORS: &[BuiltinToolDescriptor] = &[
    native_descriptor(
        "rostudio_native_toolbox",
        "Toolbox",
        "Search and insert Creator Store models, meshes, decals, audio, and plugins",
        BuiltinTool::Toolbox,
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
    ),
    native_descriptor(
        "rostudio_native_terrain_editor",
        "Terrain Editor",
        "Generate, sculpt, paint, and modify voxel terrain directly in the 3D viewport",
        BuiltinTool::TerrainEditor,
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_pointer_input(),
    ),
    native_descriptor(
        "rostudio_native_draggers",
        "Transform Draggers",
        "Select, translate, scale, and rotate BaseParts and Models in the viewport",
        BuiltinTool::Draggers,
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
    ),
    native_descriptor(
        "rostudio_native_view_selector",
        "View Selector",
        "Viewport orientation cube for orbiting and snapping the editor camera",
        BuiltinTool::ViewSelector,
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_pointer_input(),
    ),
    native_descriptor(
        "rostudio_native_rig_builder",
        "Rig Builder",
        "Spawn R6 and R15 character rigs configured for animation and playtesting",
        BuiltinTool::RigBuilder,
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
    ),
    native_descriptor(
        "rostudio_native_material_picker",
        "Material Picker",
        "Browse and assign built-in materials and MaterialVariants to selected parts",
        BuiltinTool::MaterialPicker,
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    native_descriptor(
        "rostudio_native_animation_editor",
        "Animation Editor",
        "Create, edit, and preview keyframe tracks for rigged characters and models",
        BuiltinTool::AnimationEditor,
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    native_descriptor(
        "rostudio_native_ui_editor",
        "UI Editor",
        "Interactively select, resize, align, and position ScreenGui elements on the canvas",
        BuiltinTool::UiEditor,
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
    ),
];

/// Catalog of bundled Luau/Vide utility plugins shipped alongside RoStudio.
pub const BUNDLED_LUAU_DESCRIPTORS: &[BuiltinToolDescriptor] = &[
    bundled_descriptor(
        "rostudio_9SliceEditor",
        "9-Slice Editor",
        "Interactive SliceCenter inset editor for ImageLabel and ImageButton (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_AlignmentTool",
        "Alignment Tool",
        "Align and distribute selected parts along X, Y, or Z axes (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_AudioDiscovery",
        "Audio Discovery",
        "Search, audition, and insert audio assets into the active place (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
    ),
    bundled_descriptor(
        "rostudio_CollisionGroups",
        "Collision Groups",
        "Manage PhysicsService collision groups and pairwise collision rules (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
    ),
    bundled_descriptor(
        "rostudio_EventEmulator",
        "Event Emulator",
        "Simulate Lifecycle, Memory, and Input events during Studio testing (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action(),
    ),
    bundled_descriptor(
        "rostudio_FindInPlace",
        "Find In Place",
        "Query scripts and instance properties across the entire DataModel (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_ForceVisualizationControl",
        "Force Visualization Control",
        "Configure viewport overlays for constraints, welds, and physical forces (Luau / Vide)",
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action(),
    ),
    bundled_descriptor(
        "rostudio_LocalizationTools",
        "Localization Tools",
        "Inspect and update LocalizationTable translation entries (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
    ),
    bundled_descriptor(
        "rostudio_MaterialManager",
        "Material Manager",
        "Author, organize, and apply custom MaterialVariants (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_ObjectBrowser",
        "Object Browser",
        "Explore Roblox class inheritance, properties, methods, and events (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action(),
    ),
    bundled_descriptor(
        "rostudio_PathEditor",
        "Path Editor",
        "Edit Path2D control points directly in the viewport (Luau / Vide)",
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
    ),
    bundled_descriptor(
        "rostudio_PivotEditor",
        "Pivot Editor",
        "Adjust Model and BasePart PivotOffset transforms in the viewport (Luau / Vide)",
        ToolCapabilities::empty()
            .with_viewport_overlay()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection()
            .with_pointer_input(),
    ),
    bundled_descriptor(
        "rostudio_PlayerEmulator",
        "Player Emulator",
        "Preview player locale, policy, and regional behavior settings (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action(),
    ),
    bundled_descriptor(
        "rostudio_StyleEditor",
        "Style Editor",
        "Inspect and edit StyleSheet rules and design tokens (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_TagEditor",
        "Tag Editor",
        "Assign and filter CollectionService tags on selected instances (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_TextureViewer",
        "Texture Viewer",
        "Inspect surface textures, decals, and MeshPart TextureIDs (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_uses_selection(),
    ),
    bundled_descriptor(
        "rostudio_WindControl",
        "Wind Control",
        "Interactively tune Workspace.GlobalWind direction and speed (Luau / Vide)",
        ToolCapabilities::empty()
            .with_dock_widget()
            .with_ribbon_action()
            .with_modifies_document(),
    ),
];

// ---------------------------------------------------------------------------
// Registry queries & formatting
// ---------------------------------------------------------------------------

/// Read-only lookup facade over RoStudio's static built-in tool catalogs.
pub struct BuiltinSuiteRegistry;

impl BuiltinSuiteRegistry {
    /// Returns every native Rust built-in tool descriptor.
    pub fn all_native() -> &'static [BuiltinToolDescriptor] {
        NATIVE_TOOL_DESCRIPTORS
    }

    /// Returns every bundled Luau/Vide utility descriptor.
    pub fn all_bundled() -> &'static [BuiltinToolDescriptor] {
        BUNDLED_LUAU_DESCRIPTORS
    }

    /// Finds a descriptor by its stable identifier across both native and bundled catalogs.
    pub fn by_id(id: &str) -> Option<&'static BuiltinToolDescriptor> {
        NATIVE_TOOL_DESCRIPTORS
            .iter()
            .chain(BUNDLED_LUAU_DESCRIPTORS.iter())
            .find(|entry| entry.id == id)
    }

    /// Finds the native descriptor mapped to a specific `BuiltinTool` switch.
    pub fn for_builtin_tool(tool: BuiltinTool) -> Option<&'static BuiltinToolDescriptor> {
        NATIVE_TOOL_DESCRIPTORS
            .iter()
            .find(|entry| entry.builtin_tool == Some(tool))
    }

    /// Reports whether `tool` should run its native Rust implementation under `choices`.
    pub fn is_native_active(tool: BuiltinTool, choices: BuiltinToolChoices) -> bool {
        choices.use_native(tool)
    }

    /// Resolves a human-readable display name for a bundled Luau plugin file stem.
    pub fn pretty_bundled_name(stem: &str) -> String {
        let candidate_id = format!("rostudio_{stem}");
        if let Some(entry) = Self::by_id(&candidate_id) {
            return entry.display_name.to_owned();
        }
        split_camel_case(stem)
    }

    /// Resolves a description for a bundled Luau plugin id, falling back to a filename label.
    pub fn bundled_description(id: &str, path: &Path) -> String {
        if let Some(entry) = Self::by_id(id) {
            return entry.description.to_owned();
        }
        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("Bundled Luau / Vide plugin ({filename})")
    }
}

fn split_camel_case(input: &str) -> String {
    let mut formatted = String::with_capacity(input.len() + 4);
    for (index, ch) in input.chars().enumerate() {
        if index > 0 && ch.is_uppercase() {
            formatted.push(' ');
        }
        formatted.push(ch);
    }
    formatted
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use rostudio_core::rostudio_settings::ToolImpl;

    #[test]
    fn catalog_ids_are_globally_unique_and_lookup_succeeds() {
        let mut ids = HashSet::new();
        for desc in BuiltinSuiteRegistry::all_native()
            .iter()
            .chain(BuiltinSuiteRegistry::all_bundled().iter())
        {
            assert!(ids.insert(desc.id), "duplicate suite id: {}", desc.id);
            assert_eq!(BuiltinSuiteRegistry::by_id(desc.id), Some(desc));
            assert!(!desc.display_name.is_empty());
            assert!(!desc.description.is_empty());
        }
    }

    #[test]
    fn all_builtin_tools_map_to_native_descriptors() {
        for tool in BuiltinTool::ALL {
            let desc = BuiltinSuiteRegistry::for_builtin_tool(tool)
                .unwrap_or_else(|| panic!("no native descriptor registered for {tool:?}"));
            assert_eq!(desc.kind, BuiltinToolKind::NativeRust);
            assert_eq!(desc.builtin_tool, Some(tool));
            assert!(desc.default_enabled);
        }

        let ui = BuiltinSuiteRegistry::for_builtin_tool(BuiltinTool::UiEditor).unwrap();
        assert_eq!(ui.id, "rostudio_native_ui_editor");
        assert!(ui.capabilities.viewport_overlay);
        assert!(ui.capabilities.modifies_document);
        assert!(ui.capabilities.uses_selection);
        assert!(ui.capabilities.handles_pointer_input);
        assert!(!ui.capabilities.dock_widget);
    }

    #[test]
    fn native_activation_respects_builtin_tool_choices() {
        let mut choices = BuiltinToolChoices::default();
        assert!(BuiltinSuiteRegistry::is_native_active(
            BuiltinTool::Toolbox,
            choices
        ));

        choices.plugins_enabled = true;
        choices.toolbox = ToolImpl::Roblox;
        assert!(!BuiltinSuiteRegistry::is_native_active(
            BuiltinTool::Toolbox,
            choices
        ));
        assert!(BuiltinSuiteRegistry::is_native_active(
            BuiltinTool::UiEditor,
            choices
        ));
    }

    #[test]
    fn bundled_name_and_description_resolution_handles_known_and_unknown_entries() {
        assert_eq!(
            BuiltinSuiteRegistry::pretty_bundled_name("9SliceEditor"),
            "9-Slice Editor"
        );
        assert_eq!(
            BuiltinSuiteRegistry::pretty_bundled_name("TagEditor"),
            "Tag Editor"
        );
        assert_eq!(
            BuiltinSuiteRegistry::pretty_bundled_name("SampleUtility"),
            "Sample Utility"
        );

        let known_desc = BuiltinSuiteRegistry::bundled_description(
            "rostudio_WindControl",
            Path::new("WindControl.luau"),
        );
        assert!(known_desc.contains("GlobalWind"));

        let fallback_desc = BuiltinSuiteRegistry::bundled_description(
            "rostudio_SampleUtility",
            Path::new("/suite/SampleUtility.luau"),
        );
        assert_eq!(fallback_desc, "Bundled Luau / Vide plugin (SampleUtility.luau)");
    }
}
