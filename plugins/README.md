# Built-in Studio Plugins

Clean-room Luau implementations of built-in Roblox Studio plugins using only standard Roblox Plugin APIs (`plugin:CreateToolbar`, `plugin:CreateDockWidgetPluginGui`, `Selection`, `ChangeHistoryService`, and standard `GuiObject` instances).

## Layout

- `_packages/Theme.luau` — Shared Studio theme palette and lightweight UI/history helper module. Every plugin can load it when mounted as a sibling module and includes a self-contained fallback when run standalone.
- `<PluginName>/init.server.luau` — Self-contained Studio plugin entry point.

## Included Plugins

1. **9SliceEditor** — Edits `ScaleType`, `SliceCenter`, and `SliceScale` on selected `ImageLabel` / `ImageButton` instances with a live slice-guide preview.
2. **AlignmentTool** — Aligns selected `BasePart` and `Model` instances along X, Y, or Z axes (Min, Center, Max) relative to selection bounds or the active object.
3. **AudioDiscovery** — Lists and previews `Sound` instances in the place and inserts new `Sound` instances by AssetId.
4. **CollisionGroups** — Manages `PhysicsService` collision groups, assigns groups to selected parts, and toggles the pair collision matrix.
5. **EventEmulator** — Inspects `RemoteEvent` and `BindableEvent` instances and triggers them with custom arguments for local testing.
6. **FindInPlace** — Searches across all `LuaSourceContainer` scripts with match counts, line previews, and jump-to-script navigation.
7. **ForceVisualizationControl** — Toggles visibility and enabled state of `VectorForce`, `LinearVelocity`, `AngularVelocity`, and `Torque` constraints.
8. **LocalizationTools** — Inspects `LocalizationTable` entries, adds or updates translation keys, and exports CSV text.
9. **MaterialManager** — Browses `Enum.Material` and `MaterialService` `MaterialVariant` overrides, applies them to selected parts, and creates new variants.
10. **ObjectBrowser** — Searchable reference browser for common Roblox classes, properties, methods, and events with one-click instance insertion.
11. **PathEditor** — Inspects, adds, edits, and removes `Path2DControlPoint` entries on selected `Path2D` instances.
12. **PivotEditor** — Inspects, edits, centers, and resets `PivotOffset` / `WorldPivot` on selected `BasePart` and `Model` instances.
13. **PlayerEmulator** — Persists local test locale, country/region, and policy simulation settings via `plugin:SetSetting`.
14. **StyleEditor** — Inspects and creates `StyleSheet`, `StyleRule`, and `StyleLink` instances in the DataModel.
15. **TagEditor** — Manages `CollectionService` tags on selected instances (add, remove, filter, and select all tagged instances).
16. **TextureViewer** — Lists unique texture asset IDs across `Decal`, `Texture`, `ImageLabel`, `ImageButton`, `MeshPart`, and `SurfaceAppearance` instances with preview and selection jump.
17. **WindControl** — Edits `workspace.GlobalWind` X/Y/Z components with wind presets and reset.
