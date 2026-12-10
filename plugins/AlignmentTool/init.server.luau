-- Built-in Studio Plugin: Alignment Tool
-- Aligns selected BasePart / Model instances along X, Y, or Z (Min / Center / Max).

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Model"
local WIDGET_ID = "CleanRoom_AlignmentTool"

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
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
		palette.border = p.Border
		palette.text = p.Text
		palette.muted = p.MutedText
		palette.accent = p.Accent
		palette.button = p.Button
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
		warn("[AlignmentTool]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"AlignmentToolToggle",
	"Align selected BasePart and Model instances along X, Y, or Z",
	"",
	"Align Tool"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	280,
	300,
	240,
	260
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Alignment Tool"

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
list.Padding = UDim.new(0, 8)
list.SortOrder = Enum.SortOrder.LayoutOrder
list.Parent = root

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 20)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSansBold
statusLabel.TextSize = 14
statusLabel.TextColor3 = palette.text
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Select 2+ BaseParts or Models"
statusLabel.LayoutOrder = 1
statusLabel.Parent = root

local selectedMode = "Center" -- "Min" | "Center" | "Max"
local selectedRelative = "Selection" -- "Selection" | "Active"
local activeAxes = { X = true, Y = false, Z = false }

local function makeHeader(text: string, order: number)
	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(1, 0, 0, 18)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSansSemibold
	lbl.TextSize = 13
	lbl.TextColor3 = palette.muted
	lbl.TextXAlignment = Enum.TextXAlignment.Left
	lbl.Text = text
	lbl.LayoutOrder = order
	lbl.Parent = root
end

local function makeRow(order: number): Frame
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 28)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = root
	local hl = Instance.new("UIListLayout")
	hl.FillDirection = Enum.FillDirection.Horizontal
	hl.Padding = UDim.new(0, 4)
	hl.SortOrder = Enum.SortOrder.LayoutOrder
	hl.Parent = row
	return row
end

local function makeBtn(parent: Instance, text: string, widthScale: number, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(widthScale, -3, 1, 0)
	btn.BackgroundColor3 = palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 14
	btn.TextColor3 = palette.text
	btn.Text = text
	btn.LayoutOrder = order
	btn.Parent = parent
	local c = Instance.new("UICorner")
	c.CornerRadius = UDim.new(0, 4)
	c.Parent = btn
	return btn
end

makeHeader("Alignment Mode", 2)
local modeRow = makeRow(3)
local modeButtons = {
	Min = makeBtn(modeRow, "Min", 1 / 3, 1),
	Center = makeBtn(modeRow, "Center", 1 / 3, 2),
	Max = makeBtn(modeRow, "Max", 1 / 3, 3),
}

makeHeader("Axes", 4)
local axisRow = makeRow(5)
local axisButtons = {
	X = makeBtn(axisRow, "X", 1 / 3, 1),
	Y = makeBtn(axisRow, "Y", 1 / 3, 2),
	Z = makeBtn(axisRow, "Z", 1 / 3, 3),
}

makeHeader("Relative To", 6)
local relRow = makeRow(7)
local relButtons = {
	Selection = makeBtn(relRow, "Selection Bounds", 0.5, 1),
	Active = makeBtn(relRow, "First Selected", 0.5, 2),
}

local alignBtn = Instance.new("TextButton")
alignBtn.Size = UDim2.new(1, 0, 0, 32)
alignBtn.BackgroundColor3 = palette.accent
alignBtn.BorderSizePixel = 0
alignBtn.Font = Enum.Font.SourceSansBold
alignBtn.TextSize = 15
alignBtn.TextColor3 = palette.text
alignBtn.Text = "Align"
alignBtn.LayoutOrder = 8
alignBtn.Parent = root
local alignCorner = Instance.new("UICorner")
alignCorner.CornerRadius = UDim.new(0, 4)
alignCorner.Parent = alignBtn

local function updateButtonStyles()
	for mode, btn in pairs(modeButtons) do
		btn.BackgroundColor3 = if selectedMode == mode then palette.accent else palette.button
	end
	for axis, btn in pairs(axisButtons) do
		btn.BackgroundColor3 = if activeAxes[axis] then palette.accent else palette.button
	end
	for rel, btn in pairs(relButtons) do
		btn.BackgroundColor3 = if selectedRelative == rel then palette.accent else palette.button
	end
end

for mode, btn in pairs(modeButtons) do
	btn.MouseButton1Click:Connect(function()
		selectedMode = mode
		updateButtonStyles()
	end)
end

for axis, btn in pairs(axisButtons) do
	btn.MouseButton1Click:Connect(function()
		activeAxes[axis] = not activeAxes[axis]
		updateButtonStyles()
	end)
end

for rel, btn in pairs(relButtons) do
	btn.MouseButton1Click:Connect(function()
		selectedRelative = rel
		updateButtonStyles()
	end)
end

-- Compute axis-aligned world bounding box for a BasePart or Model
local function getWorldAABB(inst: Instance): (Vector3, Vector3)?
	if inst:IsA("BasePart") then
		local cf = inst.CFrame
		local s = inst.Size * 0.5
		local rx = math.abs(cf.RightVector.X) * s.X + math.abs(cf.UpVector.X) * s.Y + math.abs(cf.LookVector.X) * s.Z
		local ry = math.abs(cf.RightVector.Y) * s.X + math.abs(cf.UpVector.Y) * s.Y + math.abs(cf.LookVector.Y) * s.Z
		local rz = math.abs(cf.RightVector.Z) * s.X + math.abs(cf.UpVector.Z) * s.Y + math.abs(cf.LookVector.Z) * s.Z
		local ext = Vector3.new(rx, ry, rz)
		return cf.Position - ext, cf.Position + ext
	elseif inst:IsA("Model") then
		local cf, size = inst:GetBoundingBox()
		local s = size * 0.5
		local rx = math.abs(cf.RightVector.X) * s.X + math.abs(cf.UpVector.X) * s.Y + math.abs(cf.LookVector.X) * s.Z
		local ry = math.abs(cf.RightVector.Y) * s.X + math.abs(cf.UpVector.Y) * s.Y + math.abs(cf.LookVector.Y) * s.Z
		local rz = math.abs(cf.RightVector.Z) * s.X + math.abs(cf.UpVector.Z) * s.Y + math.abs(cf.LookVector.Z) * s.Z
		local ext = Vector3.new(rx, ry, rz)
		return cf.Position - ext, cf.Position + ext
	end
	return nil
end

local function getAlignableSelection(): { Instance }
	local items = {}
	for _, inst in ipairs(Selection:Get()) do
		if inst:IsA("BasePart") or inst:IsA("Model") then
			table.insert(items, inst)
		end
	end
	return items
end

local function refreshStatus()
	local items = getAlignableSelection()
	if #items < 2 then
		statusLabel.Text = string.format("Select 2+ BaseParts or Models (%d selected)", #items)
	else
		statusLabel.Text = string.format("Ready to align %d objects", #items)
	end
end

local function performAlign()
	local items = getAlignableSelection()
	if #items < 2 then
		refreshStatus()
		return
	end
	if not (activeAxes.X or activeAxes.Y or activeAxes.Z) then
		statusLabel.Text = "Enable at least one axis (X, Y, or Z)"
		return
	end

	local bounds = {}
	local groupMin = Vector3.new(math.huge, math.huge, math.huge)
	local groupMax = Vector3.new(-math.huge, -math.huge, -math.huge)

	for _, inst in ipairs(items) do
		local bMin, bMax = getWorldAABB(inst)
		if bMin and bMax then
			table.insert(bounds, { inst = inst, min = bMin, max = bMax })
			groupMin = Vector3.new(
				math.min(groupMin.X, bMin.X),
				math.min(groupMin.Y, bMin.Y),
				math.min(groupMin.Z, bMin.Z)
			)
			groupMax = Vector3.new(
				math.max(groupMax.X, bMax.X),
				math.max(groupMax.Y, bMax.Y),
				math.max(groupMax.Z, bMax.Z)
			)
		end
	end

	if #bounds < 2 then
		return
	end

	local refMin = if selectedRelative == "Active" then bounds[1].min else groupMin
	local refMax = if selectedRelative == "Active" then bounds[1].max else groupMax
	local refCenter = (refMin + refMax) * 0.5

	recordHistory("Align Selection", function()
		for _, entry in ipairs(bounds) do
			local center = (entry.min + entry.max) * 0.5
			local dx, dy, dz = 0, 0, 0

			if selectedMode == "Min" then
				if activeAxes.X then dx = refMin.X - entry.min.X end
				if activeAxes.Y then dy = refMin.Y - entry.min.Y end
				if activeAxes.Z then dz = refMin.Z - entry.min.Z end
			elseif selectedMode == "Max" then
				if activeAxes.X then dx = refMax.X - entry.max.X end
				if activeAxes.Y then dy = refMax.Y - entry.max.Y end
				if activeAxes.Z then dz = refMax.Z - entry.max.Z end
			else
				if activeAxes.X then dx = refCenter.X - center.X end
				if activeAxes.Y then dy = refCenter.Y - center.Y end
				if activeAxes.Z then dz = refCenter.Z - center.Z end
			end

			local delta = Vector3.new(dx, dy, dz)
			if delta.Magnitude > 1e-5 then
				local inst = entry.inst
				if inst:IsA("BasePart") then
					inst.CFrame = inst.CFrame + delta
				elseif inst:IsA("Model") then
					inst:PivotTo(inst:GetPivot() + delta)
				end
			end
		end
	end)
end

alignBtn.MouseButton1Click:Connect(performAlign)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshStatus()
	end
end))
table.insert(connections, Selection.SelectionChanged:Connect(function()
	if widget.Enabled then
		refreshStatus()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)

updateButtonStyles()
refreshStatus()
