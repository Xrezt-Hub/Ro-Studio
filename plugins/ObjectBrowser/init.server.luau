-- Built-in Studio Plugin: Object Browser
-- Searchable reference browser for common Roblox classes, properties, methods, and events.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "View"
local WIDGET_ID = "CleanRoom_ObjectBrowser"

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
	input = Color3.fromRGB(30, 30, 32),
	border = Color3.fromRGB(68, 68, 72),
	text = Color3.fromRGB(235, 235, 238),
	muted = Color3.fromRGB(165, 165, 172),
	accent = Color3.fromRGB(0, 122, 204),
	button = Color3.fromRGB(60, 60, 64),
}

local function loadTheme()
	local ok, mod = pcall(function()
		return require(script.Parent.Parent._packages.Theme)
	end)
	if ok and type(mod) == "table" and mod.getPalette then
		local p = mod.getPalette()
		palette.bg = p.Background
		palette.panel = p.Panel
		palette.input = p.Input
		palette.border = p.Border
		palette.text = p.Text
		palette.muted = p.MutedText
		palette.accent = p.Accent
		palette.button = p.Button
	end
end
loadTheme()

type ClassDoc = {
	name: string,
	inherits: string?,
	creatable: boolean,
	properties: { string },
	methods: { string },
	events: { string },
}

local CLASS_CATALOG: { ClassDoc } = {
	{
		name = "Instance",
		inherits = nil,
		creatable = false,
		properties = { "Name", "ClassName", "Parent", "Archivable" },
		methods = { "Clone()", "Destroy()", "FindFirstChild(name)", "GetChildren()", "GetDescendants()", "IsA(className)", "GetAttribute(name)", "SetAttribute(name, value)" },
		events = { "AncestryChanged", "AttributeChanged", "Changed", "ChildAdded", "ChildRemoved", "Destroying" },
	},
	{
		name = "BasePart",
		inherits = "PVInstance",
		creatable = false,
		properties = { "Anchored", "CanCollide", "CanQuery", "CanTouch", "CFrame", "Color", "CollisionGroup", "Material", "MaterialVariant", "Position", "Size", "Transparency" },
		methods = { "ApplyImpulse(impulse)", "GetPivot()", "PivotTo(cframe)", "GetTouchingParts()" },
		events = { "Touched", "TouchEnded" },
	},
	{
		name = "Part",
		inherits = "BasePart",
		creatable = true,
		properties = { "Shape", "Size", "CFrame", "Color", "Material", "Anchored", "CanCollide" },
		methods = { "Clone()", "Destroy()", "PivotTo(cframe)" },
		events = { "Touched", "TouchEnded" },
	},
	{
		name = "MeshPart",
		inherits = "BasePart",
		creatable = true,
		properties = { "MeshId", "TextureID", "DoubleSided", "RenderFidelity", "CollisionFidelity" },
		methods = { "ApplyMesh(meshPart)" },
		events = { "Touched", "TouchEnded" },
	},
	{
		name = "Model",
		inherits = "PVInstance",
		creatable = true,
		properties = { "PrimaryPart", "WorldPivot", "LevelOfDetail" },
		methods = { "GetBoundingBox()", "GetExtentsSize()", "GetPivot()", "PivotTo(cframe)", "ScaleTo(scale)", "GetScale()" },
		events = { "DescendantAdded", "DescendantRemoving" },
	},
	{
		name = "Folder",
		inherits = "Instance",
		creatable = true,
		properties = { "Name", "Parent" },
		methods = { "GetChildren()", "FindFirstChild(name)" },
		events = { "ChildAdded", "ChildRemoved" },
	},
	{
		name = "Script",
		inherits = "BaseScript",
		creatable = true,
		properties = { "Enabled", "RunContext", "Source" },
		methods = { "Clone()", "Destroy()" },
		events = { "Changed" },
	},
	{
		name = "LocalScript",
		inherits = "BaseScript",
		creatable = true,
		properties = { "Enabled", "Source" },
		methods = { "Clone()", "Destroy()" },
		events = { "Changed" },
	},
	{
		name = "ModuleScript",
		inherits = "LuaSourceContainer",
		creatable = true,
		properties = { "Source" },
		methods = { "Clone()", "Destroy()" },
		events = { "Changed" },
	},
	{
		name = "Humanoid",
		inherits = "Instance",
		creatable = true,
		properties = { "Health", "MaxHealth", "WalkSpeed", "JumpPower", "JumpHeight", "HipHeight", "RigType" },
		methods = { "ChangeState(state)", "GetState()", "Move(direction)", "MoveTo(position)", "TakeDamage(amount)" },
		events = { "Died", "HealthChanged", "Running", "StateChanged" },
	},
	{
		name = "Camera",
		inherits = "Instance",
		creatable = true,
		properties = { "CFrame", "Focus", "FieldOfView", "CameraType", "CameraSubject", "ViewportSize" },
		methods = { "WorldToViewportPoint(pos)", "ViewportPointToRay(x, y)" },
		events = { "Changed" },
	},
	{
		name = "ScreenGui",
		inherits = "LayerCollector",
		creatable = true,
		properties = { "Enabled", "DisplayOrder", "IgnoreGuiInset", "ResetOnSpawn", "ZIndexBehavior" },
		methods = { "GetChildren()", "Destroy()" },
		events = { "Changed" },
	},
	{
		name = "Frame",
		inherits = "GuiObject",
		creatable = true,
		properties = { "Size", "Position", "AnchorPoint", "BackgroundColor3", "BackgroundTransparency", "ClipsDescendants", "Visible", "LayoutOrder" },
		methods = { "TweenPosition(...)", "TweenSize(...)" },
		events = { "InputBegan", "InputEnded", "MouseEnter", "MouseLeave" },
	},
	{
		name = "TextLabel",
		inherits = "GuiObject",
		creatable = true,
		properties = { "Text", "TextColor3", "TextSize", "Font", "TextWrapped", "TextScaled", "TextXAlignment", "TextYAlignment" },
		methods = { "Clone()", "Destroy()" },
		events = { "Changed" },
	},
	{
		name = "TextButton",
		inherits = "GuiButton",
		creatable = true,
		properties = { "Text", "AutoButtonColor", "Modal", "Selected" },
		methods = { "Clone()", "Destroy()" },
		events = { "Activated", "MouseButton1Click", "MouseButton1Down", "MouseButton1Up" },
	},
	{
		name = "ImageLabel",
		inherits = "GuiObject",
		creatable = true,
		properties = { "Image", "ImageColor3", "ImageTransparency", "ScaleType", "SliceCenter", "SliceScale" },
		methods = { "Clone()", "Destroy()" },
		events = { "Changed" },
	},
	{
		name = "Sound",
		inherits = "Instance",
		creatable = true,
		properties = { "SoundId", "Volume", "PlaybackSpeed", "Looped", "Playing", "TimePosition", "TimeLength" },
		methods = { "Play()", "Pause()", "Resume()", "Stop()" },
		events = { "Ended", "Loaded", "Played", "Stopped" },
	},
	{
		name = "RemoteEvent",
		inherits = "BaseRemoteEvent",
		creatable = true,
		properties = { "Name", "Parent" },
		methods = { "FireServer(...)", "FireClient(player, ...)", "FireAllClients(...)" },
		events = { "OnServerEvent", "OnClientEvent" },
	},
	{
		name = "BindableEvent",
		inherits = "Instance",
		creatable = true,
		properties = { "Name", "Parent" },
		methods = { "Fire(...)" },
		events = { "Event" },
	},
	{
		name = "ProximityPrompt",
		inherits = "Instance",
		creatable = true,
		properties = { "ActionText", "ObjectText", "HoldDuration", "KeyboardKeyCode", "MaxActivationDistance", "Enabled" },
		methods = { "InputHoldBegin()", "InputHoldEnd()" },
		events = { "Triggered", "PromptShown", "PromptHidden" },
	},
	{
		name = "Path2D",
		inherits = "GuiBase",
		creatable = true,
		properties = { "Color3", "Thickness", "Closed", "Visible", "ZIndex" },
		methods = { "GetControlPoints()", "SetControlPoints(points)", "GetPositionOnCurve(t)" },
		events = { "Changed" },
	},
	{
		name = "StyleSheet",
		inherits = "StyleBase",
		creatable = true,
		properties = { "Name", "Parent" },
		methods = { "GetAttribute(name)", "SetAttribute(name, value)" },
		events = { "ChildAdded", "ChildRemoved" },
	},
	{
		name = "MaterialVariant",
		inherits = "Instance",
		creatable = true,
		properties = { "BaseMaterial", "ColorMap", "MetalnessMap", "NormalMap", "RoughnessMap", "StudsPerTile" },
		methods = { "Clone()", "Destroy()" },
		events = { "Changed" },
	},
}

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"ObjectBrowserToggle",
	"Browse Roblox classes, properties, methods, and events",
	"",
	"Object Browser"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	540,
	420,
	380,
	280
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Object Browser"

local root = Instance.new("Frame")
root.Size = UDim2.fromScale(1, 1)
root.BackgroundColor3 = palette.bg
root.BorderSizePixel = 0
root.Parent = widget

local pad = Instance.new("UIPadding")
pad.PaddingTop = UDim.new(0, 8)
pad.PaddingBottom = UDim.new(0, 8)
pad.PaddingLeft = UDim.new(0, 8)
pad.PaddingRight = UDim.new(0, 8)
pad.Parent = root

local searchBox = Instance.new("TextBox")
searchBox.Size = UDim2.new(1, 0, 0, 26)
searchBox.BackgroundColor3 = palette.input
searchBox.BorderColor3 = palette.border
searchBox.BorderSizePixel = 1
searchBox.ClearTextOnFocus = false
searchBox.Font = Enum.Font.SourceSans
searchBox.TextSize = 14
searchBox.TextColor3 = palette.text
searchBox.PlaceholderColor3 = palette.muted
searchBox.PlaceholderText = "Search classes or members..."
searchBox.Text = ""
searchBox.TextXAlignment = Enum.TextXAlignment.Left
searchBox.Parent = root

local leftPane = Instance.new("ScrollingFrame")
leftPane.Size = UDim2.new(0.38, -4, 1, -34)
leftPane.Position = UDim2.fromOffset(0, 34)
leftPane.BackgroundColor3 = palette.panel
leftPane.BorderColor3 = palette.border
leftPane.BorderSizePixel = 1
leftPane.ScrollBarThickness = 6
leftPane.AutomaticCanvasSize = Enum.AutomaticSize.Y
leftPane.CanvasSize = UDim2.new(0, 0, 0, 0)
leftPane.Parent = root

local leftList = Instance.new("UIListLayout")
leftList.Padding = UDim.new(0, 2)
leftList.SortOrder = Enum.SortOrder.LayoutOrder
leftList.Parent = leftPane

local rightPane = Instance.new("ScrollingFrame")
rightPane.Size = UDim2.new(0.62, -4, 1, -34)
rightPane.Position = UDim2.new(0.38, 4, 0, 34)
rightPane.BackgroundColor3 = palette.panel
rightPane.BorderColor3 = palette.border
rightPane.BorderSizePixel = 1
rightPane.ScrollBarThickness = 6
rightPane.AutomaticCanvasSize = Enum.AutomaticSize.Y
rightPane.CanvasSize = UDim2.new(0, 0, 0, 0)
rightPane.Parent = root

local rightPad = Instance.new("UIPadding")
rightPad.PaddingTop = UDim.new(0, 6)
rightPad.PaddingBottom = UDim.new(0, 6)
rightPad.PaddingLeft = UDim.new(0, 8)
rightPad.PaddingRight = UDim.new(0, 8)
rightPad.Parent = rightPane

local rightList = Instance.new("UIListLayout")
rightList.Padding = UDim.new(0, 4)
rightList.SortOrder = Enum.SortOrder.LayoutOrder
rightList.Parent = rightPane

local selectedDoc: ClassDoc = CLASS_CATALOG[1]

local function renderDetail(doc: ClassDoc)
	selectedDoc = doc
	for _, child in ipairs(rightPane:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local order = 0
	local function addLine(text: string, bold: boolean, muted: boolean)
		order += 1
		local lbl = Instance.new("TextLabel")
		lbl.Size = UDim2.new(1, -8, 0, if bold then 22 else 18)
		lbl.BackgroundTransparency = 1
		lbl.Font = if bold then Enum.Font.SourceSansBold else Enum.Font.Code
		lbl.TextSize = if bold then 15 else 12
		lbl.TextColor3 = if muted then palette.muted else palette.text
		lbl.TextXAlignment = Enum.TextXAlignment.Left
		lbl.TextTruncate = Enum.TextTruncate.AtEnd
		lbl.Text = text
		lbl.LayoutOrder = order
		lbl.Parent = rightPane
	end

	addLine(doc.name, true, false)
	addLine("Inherits: " .. (doc.inherits or "(root)"), false, true)

	if doc.creatable then
		order += 1
		local insertBtn = Instance.new("TextButton")
		insertBtn.Size = UDim2.new(0, 140, 0, 24)
		insertBtn.BackgroundColor3 = palette.accent
		insertBtn.BorderSizePixel = 0
		insertBtn.Font = Enum.Font.SourceSansSemibold
		insertBtn.TextSize = 13
		insertBtn.TextColor3 = palette.text
		insertBtn.Text = "Insert " .. doc.name
		insertBtn.LayoutOrder = order
		insertBtn.Parent = rightPane
		insertBtn.MouseButton1Click:Connect(function()
			local ok, inst = pcall(Instance.new, doc.name)
			if ok and inst then
				local sel = Selection:Get()
				inst.Parent = if #sel > 0 then sel[1] else workspace
				Selection:Set({ inst })
				pcall(function()
					ChangeHistoryService:SetWaypoint("Insert " .. doc.name)
				end)
			end
		end)
	end

	addLine("Properties", true, false)
	for _, prop in ipairs(doc.properties) do
		addLine("  • " .. prop, false, false)
	end

	addLine("Methods", true, false)
	for _, method in ipairs(doc.methods) do
		addLine("  • " .. method, false, false)
	end

	addLine("Events", true, false)
	for _, evt in ipairs(doc.events) do
		addLine("  • " .. evt, false, true)
	end
end

local function matchesDoc(doc: ClassDoc, query: string): boolean
	if query == "" then
		return true
	end
	if string.find(string.lower(doc.name), query, 1, true) then
		return true
	end
	for _, listRef in ipairs({ doc.properties, doc.methods, doc.events }) do
		for _, item in ipairs(listRef) do
			if string.find(string.lower(item), query, 1, true) then
				return true
			end
		end
	end
	return false
end

local function refreshCatalog()
	for _, child in ipairs(leftPane:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local query = string.lower(searchBox.Text)
	local order = 0
	for _, doc in ipairs(CLASS_CATALOG) do
		if matchesDoc(doc, query) then
			order += 1
			local btn = Instance.new("TextButton")
			btn.Size = UDim2.new(1, -6, 0, 24)
			btn.BackgroundColor3 = if doc == selectedDoc then palette.accent else palette.bg
			btn.BorderSizePixel = 0
			btn.Font = Enum.Font.SourceSans
			btn.TextSize = 13
			btn.TextColor3 = palette.text
			btn.TextXAlignment = Enum.TextXAlignment.Left
			btn.Text = " " .. doc.name
			btn.LayoutOrder = order
			btn.Parent = leftPane
			btn.MouseButton1Click:Connect(function()
				renderDetail(doc)
				refreshCatalog()
			end)
		end
	end
end

searchBox:GetPropertyChangedSignal("Text"):Connect(refreshCatalog)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshCatalog()
		renderDetail(selectedDoc)
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
