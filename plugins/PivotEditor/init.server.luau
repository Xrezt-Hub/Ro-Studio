-- Built-in Studio Plugin: Pivot Editor
-- Inspects, edits, centers, and resets PivotOffset / WorldPivot on selected BasePart or Model instances.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Model"
local WIDGET_ID = "CleanRoom_PivotEditor"

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
	input = Color3.fromRGB(30, 30, 32),
	border = Color3.fromRGB(68, 68, 72),
	text = Color3.fromRGB(235, 235, 238),
	muted = Color3.fromRGB(165, 165, 172),
	accent = Color3.fromRGB(0, 122, 204),
	button = Color3.fromRGB(60, 60, 64),
	danger = Color3.fromRGB(196, 62, 62),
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
		palette.danger = p.Danger
	end
end
loadTheme()

local function recordHistory(name: string, fn: () -> ())
	local okRec, rec = pcall(function()
		return ChangeHistoryService:TryBeginRecording(name, name)
	end)
	local okRun, err = pcall(fn)
	if okRec and type(rec) == "string" then
		pcall(function()
			ChangeHistoryService:FinishRecording(
				rec,
				if okRun then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel
			)
		end)
	elseif okRun then
		pcall(function()
			ChangeHistoryService:SetWaypoint(name)
		end)
	end
	if not okRun then
		warn("[PivotEditor]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"PivotEditorToggle",
	"Inspect, edit, and reset PivotOffset / WorldPivot on selected BasePart or Model",
	"",
	"Edit Pivot"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	310,
	360,
	260,
	300
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Pivot Editor"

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

local list = Instance.new("UIListLayout")
list.Padding = UDim.new(0, 6)
list.SortOrder = Enum.SortOrder.LayoutOrder
list.Parent = root

local targetLabel = Instance.new("TextLabel")
targetLabel.Size = UDim2.new(1, 0, 0, 20)
targetLabel.BackgroundTransparency = 1
targetLabel.Font = Enum.Font.SourceSansBold
targetLabel.TextSize = 14
targetLabel.TextColor3 = palette.text
targetLabel.TextXAlignment = Enum.TextXAlignment.Left
targetLabel.Text = "Select a BasePart or Model"
targetLabel.LayoutOrder = 1
targetLabel.Parent = root

local worldLabel = Instance.new("TextLabel")
worldLabel.Size = UDim2.new(1, 0, 0, 18)
worldLabel.BackgroundTransparency = 1
worldLabel.Font = Enum.Font.Code
worldLabel.TextSize = 12
worldLabel.TextColor3 = palette.muted
worldLabel.TextXAlignment = Enum.TextXAlignment.Left
worldLabel.Text = "WorldPivot: -"
worldLabel.LayoutOrder = 2
worldLabel.Parent = root

local function makeFieldRow(labelText: string, order: number): TextBox
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 24)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = root

	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(0.42, 0, 1, 0)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSans
	lbl.TextSize = 14
	lbl.TextColor3 = palette.text
	lbl.TextXAlignment = Enum.TextXAlignment.Left
	lbl.Text = labelText
	lbl.Parent = row

	local box = Instance.new("TextBox")
	box.Size = UDim2.new(0.58, 0, 1, 0)
	box.Position = UDim2.fromScale(0.42, 0)
	box.BackgroundColor3 = palette.input
	box.BorderColor3 = palette.border
	box.BorderSizePixel = 1
	box.ClearTextOnFocus = false
	box.Font = Enum.Font.SourceSans
	box.TextSize = 14
	box.TextColor3 = palette.text
	box.Text = "0"
	box.Parent = row
	return box
end

local pxBox = makeFieldRow("Offset Pos X", 3)
local pyBox = makeFieldRow("Offset Pos Y", 4)
local pzBox = makeFieldRow("Offset Pos Z", 5)
local rxBox = makeFieldRow("Offset Rot X (deg)", 6)
local ryBox = makeFieldRow("Offset Rot Y (deg)", 7)
local rzBox = makeFieldRow("Offset Rot Z (deg)", 8)

local function makeActionBtn(text: string, color: Color3, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(1, 0, 0, 28)
	btn.BackgroundColor3 = color
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 14
	btn.TextColor3 = palette.text
	btn.Text = text
	btn.LayoutOrder = order
	btn.Parent = root
	local c = Instance.new("UICorner")
	c.CornerRadius = UDim.new(0, 4)
	c.Parent = btn
	return btn
end

local applyBtn = makeActionBtn("Apply Pivot", palette.accent, 9)
local centerBtn = makeActionBtn("Center Pivot on Bounds", palette.button, 10)
local resetBtn = makeActionBtn("Reset Pivot", palette.danger, 11)

local function getTargets(): { PVInstance }
	local out = {}
	for _, inst in ipairs(Selection:Get()) do
		if inst:IsA("BasePart") or inst:IsA("Model") then
			table.insert(out, inst)
		end
	end
	return out
end

local function refresh()
	local targets = getTargets()
	if #targets == 0 then
		targetLabel.Text = "Select a BasePart or Model"
		worldLabel.Text = "WorldPivot: -"
		return
	end

	local primary = targets[1]
	targetLabel.Text = if #targets == 1
		then string.format("%s (%s)", primary.Name, primary.ClassName)
		else string.format("%d objects selected (showing %s)", #targets, primary.Name)

	local worldPivot = primary:GetPivot()
	local wp = worldPivot.Position
	worldLabel.Text = string.format("WorldPivot: (%.2f, %.2f, %.2f)", wp.X, wp.Y, wp.Z)

	local offsetCF: CFrame = CFrame.identity
	if primary:IsA("BasePart") then
		offsetCF = primary.PivotOffset
	elseif primary:IsA("Model") then
		offsetCF = primary.WorldPivot
	end

	local ox, oy, oz = offsetCF.Position.X, offsetCF.Position.Y, offsetCF.Position.Z
	local rx, ry, rz = offsetCF:ToEulerAnglesXYZ()
	pxBox.Text = string.format("%.3f", ox)
	pyBox.Text = string.format("%.3f", oy)
	pzBox.Text = string.format("%.3f", oz)
	rxBox.Text = string.format("%.2f", math.deg(rx))
	ryBox.Text = string.format("%.2f", math.deg(ry))
	rzBox.Text = string.format("%.2f", math.deg(rz))
end

applyBtn.MouseButton1Click:Connect(function()
	local targets = getTargets()
	if #targets == 0 then
		return
	end
	local x = tonumber(pxBox.Text) or 0
	local y = tonumber(pyBox.Text) or 0
	local z = tonumber(pzBox.Text) or 0
	local rx = math.rad(tonumber(rxBox.Text) or 0)
	local ry = math.rad(tonumber(ryBox.Text) or 0)
	local rz = math.rad(tonumber(rzBox.Text) or 0)
	local cf = CFrame.new(x, y, z) * CFrame.Angles(rx, ry, rz)

	recordHistory("Edit Pivot", function()
		for _, inst in ipairs(targets) do
			if inst:IsA("BasePart") then
				inst.PivotOffset = cf
			elseif inst:IsA("Model") then
				inst.WorldPivot = cf
			end
		end
	end)
	refresh()
end)

centerBtn.MouseButton1Click:Connect(function()
	local targets = getTargets()
	if #targets == 0 then
		return
	end
	recordHistory("Center Pivot on Bounds", function()
		for _, inst in ipairs(targets) do
			if inst:IsA("BasePart") then
				inst.PivotOffset = CFrame.identity
			elseif inst:IsA("Model") then
				local bboxCF = inst:GetBoundingBox()
				inst.WorldPivot = bboxCF
			end
		end
	end)
	refresh()
end)

resetBtn.MouseButton1Click:Connect(function()
	local targets = getTargets()
	if #targets == 0 then
		return
	end
	recordHistory("Reset Pivot", function()
		for _, inst in ipairs(targets) do
			if inst:IsA("BasePart") then
				inst.PivotOffset = CFrame.identity
			elseif inst:IsA("Model") then
				if inst.PrimaryPart then
					inst.WorldPivot = inst.PrimaryPart.CFrame
				else
					inst.WorldPivot = inst:GetBoundingBox()
				end
			end
		end
	end)
	refresh()
end)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refresh()
	end
end))
table.insert(connections, Selection.SelectionChanged:Connect(function()
	if widget.Enabled then
		refresh()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
