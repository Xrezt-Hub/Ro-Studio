-- Built-in Studio Plugin: Force Visualization Control
-- Toggles visualization (Visible) and Enabled state on VectorForce, LinearVelocity, AngularVelocity, and Torque constraints.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Model"
local WIDGET_ID = "CleanRoom_ForceVisualizationControl"

local FORCE_CLASSES = {
	"VectorForce",
	"LinearVelocity",
	"AngularVelocity",
	"Torque",
}

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
	border = Color3.fromRGB(68, 68, 72),
	text = Color3.fromRGB(235, 235, 238),
	muted = Color3.fromRGB(165, 165, 172),
	accent = Color3.fromRGB(0, 122, 204),
	button = Color3.fromRGB(60, 60, 64),
	success = Color3.fromRGB(54, 152, 86),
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
		palette.success = p.Success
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
		warn("[ForceVisualizationControl]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"ForceVisualizationControlToggle",
	"Toggle visualization of VectorForce, LinearVelocity, AngularVelocity, and Torque constraints",
	"",
	"Force Visuals"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	360,
	400,
	280,
	280
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Force Visualization Control"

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

local bulkRow = Instance.new("Frame")
bulkRow.Size = UDim2.new(1, 0, 0, 28)
bulkRow.BackgroundTransparency = 1
bulkRow.LayoutOrder = 1
bulkRow.Parent = root

local bulkLayout = Instance.new("UIListLayout")
bulkLayout.FillDirection = Enum.FillDirection.Horizontal
bulkLayout.Padding = UDim.new(0, 4)
bulkLayout.SortOrder = Enum.SortOrder.LayoutOrder
bulkLayout.Parent = bulkRow

local function makeBulkBtn(text: string, widthScale: number, primary: boolean, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(widthScale, -3, 1, 0)
	btn.BackgroundColor3 = if primary then palette.accent else palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 13
	btn.TextColor3 = palette.text
	btn.Text = text
	btn.LayoutOrder = order
	btn.Parent = bulkRow
	return btn
end

local showAllBtn = makeBulkBtn("Show All", 0.34, true, 1)
local hideAllBtn = makeBulkBtn("Hide All", 0.34, false, 2)
local refreshBtn = makeBulkBtn("Refresh", 0.32, false, 3)

local classBar = Instance.new("Frame")
classBar.Size = UDim2.new(1, 0, 0, 96)
classBar.BackgroundColor3 = palette.panel
classBar.BorderColor3 = palette.border
classBar.BorderSizePixel = 1
classBar.LayoutOrder = 2
classBar.Parent = root

local classList = Instance.new("UIListLayout")
classList.Padding = UDim.new(0, 2)
classList.SortOrder = Enum.SortOrder.LayoutOrder
classList.Parent = classBar

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 18)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSans
statusLabel.TextSize = 13
statusLabel.TextColor3 = palette.muted
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "0 force constraints in Workspace"
statusLabel.LayoutOrder = 3
statusLabel.Parent = root

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -162)
scroll.BackgroundColor3 = palette.panel
scroll.BorderColor3 = palette.border
scroll.BorderSizePixel = 1
scroll.ScrollBarThickness = 6
scroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
scroll.CanvasSize = UDim2.new(0, 0, 0, 0)
scroll.LayoutOrder = 4
scroll.Parent = root

local scrollList = Instance.new("UIListLayout")
scrollList.Padding = UDim.new(0, 3)
scrollList.SortOrder = Enum.SortOrder.LayoutOrder
scrollList.Parent = scroll

local function collectConstraints(): { Constraint }
	local result = {}
	for _, desc in ipairs(workspace:GetDescendants()) do
		for _, className in ipairs(FORCE_CLASSES) do
			if desc:IsA(className) then
				table.insert(result, desc :: Constraint)
				break
			end
		end
	end
	return result
end

local function setVisibility(targets: { Constraint }, visible: boolean, label: string)
	recordHistory(label, function()
		for _, c in ipairs(targets) do
			c.Visible = visible
		end
	end)
end

local function refresh()
	for _, child in ipairs(classBar:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local constraints = collectConstraints()
	local byClass: { [string]: { Constraint } } = {}
	for _, cls in ipairs(FORCE_CLASSES) do
		byClass[cls] = {}
	end
	for _, c in ipairs(constraints) do
		if byClass[c.ClassName] then
			table.insert(byClass[c.ClassName], c)
		end
	end

	for idx, cls in ipairs(FORCE_CLASSES) do
		local items = byClass[cls]
		local visibleCount = 0
		for _, c in ipairs(items) do
			if c.Visible then
				visibleCount += 1
			end
		end

		local row = Instance.new("Frame")
		row.Size = UDim2.new(1, 0, 0, 22)
		row.BackgroundTransparency = 1
		row.LayoutOrder = idx
		row.Parent = classBar

		local lbl = Instance.new("TextLabel")
		lbl.Size = UDim2.new(1, -116, 1, 0)
		lbl.Position = UDim2.fromOffset(6, 0)
		lbl.BackgroundTransparency = 1
		lbl.Font = Enum.Font.SourceSansSemibold
		lbl.TextSize = 13
		lbl.TextColor3 = palette.text
		lbl.TextXAlignment = Enum.TextXAlignment.Left
		lbl.Text = string.format("%s (%d/%d visible)", cls, visibleCount, #items)
		lbl.Parent = row

		local onBtn = Instance.new("TextButton")
		onBtn.Size = UDim2.new(0, 50, 0, 18)
		onBtn.Position = UDim2.new(1, -108, 0, 2)
		onBtn.BackgroundColor3 = palette.success
		onBtn.BorderSizePixel = 0
		onBtn.Font = Enum.Font.SourceSansSemibold
		onBtn.TextSize = 12
		onBtn.TextColor3 = palette.text
		onBtn.Text = "Show"
		onBtn.Parent = row
		onBtn.MouseButton1Click:Connect(function()
			setVisibility(items, true, "Show " .. cls)
			refresh()
		end)

		local offBtn = Instance.new("TextButton")
		offBtn.Size = UDim2.new(0, 50, 0, 18)
		offBtn.Position = UDim2.new(1, -54, 0, 2)
		offBtn.BackgroundColor3 = palette.button
		offBtn.BorderSizePixel = 0
		offBtn.Font = Enum.Font.SourceSansSemibold
		offBtn.TextSize = 12
		offBtn.TextColor3 = palette.text
		offBtn.Text = "Hide"
		offBtn.Parent = row
		offBtn.MouseButton1Click:Connect(function()
			setVisibility(items, false, "Hide " .. cls)
			refresh()
		end)
	end

	statusLabel.Text = string.format("%d force constraint(s) in Workspace", #constraints)

	for idx, c in ipairs(constraints) do
		local row = Instance.new("Frame")
		row.Size = UDim2.new(1, -8, 0, 26)
		row.BackgroundColor3 = palette.bg
		row.BorderSizePixel = 0
		row.LayoutOrder = idx
		row.Parent = scroll

		local nameBtn = Instance.new("TextButton")
		nameBtn.Size = UDim2.new(1, -118, 1, 0)
		nameBtn.Position = UDim2.fromOffset(4, 0)
		nameBtn.BackgroundTransparency = 1
		nameBtn.Font = Enum.Font.SourceSans
		nameBtn.TextSize = 13
		nameBtn.TextColor3 = palette.text
		nameBtn.TextXAlignment = Enum.TextXAlignment.Left
		nameBtn.TextTruncate = Enum.TextTruncate.AtEnd
		nameBtn.Text = string.format("[%s] %s", c.ClassName, c.Name)
		nameBtn.Parent = row
		nameBtn.MouseButton1Click:Connect(function()
			Selection:Set({ c })
		end)

		local visBtn = Instance.new("TextButton")
		visBtn.Size = UDim2.new(0, 52, 0, 20)
		visBtn.Position = UDim2.new(1, -110, 0, 3)
		visBtn.BackgroundColor3 = if c.Visible then palette.success else palette.button
		visBtn.BorderSizePixel = 0
		visBtn.Font = Enum.Font.SourceSansSemibold
		visBtn.TextSize = 11
		visBtn.TextColor3 = palette.text
		visBtn.Text = if c.Visible then "Visible" else "Hidden"
		visBtn.Parent = row
		visBtn.MouseButton1Click:Connect(function()
			recordHistory("Toggle Constraint Visible", function()
				c.Visible = not c.Visible
			end)
			refresh()
		end)

		local enBtn = Instance.new("TextButton")
		enBtn.Size = UDim2.new(0, 52, 0, 20)
		enBtn.Position = UDim2.new(1, -54, 0, 3)
		enBtn.BackgroundColor3 = if c.Enabled then palette.accent else palette.button
		enBtn.BorderSizePixel = 0
		enBtn.Font = Enum.Font.SourceSansSemibold
		enBtn.TextSize = 11
		enBtn.TextColor3 = palette.text
		enBtn.Text = if c.Enabled then "Enabled" else "Off"
		enBtn.Parent = row
		enBtn.MouseButton1Click:Connect(function()
			recordHistory("Toggle Constraint Enabled", function()
				c.Enabled = not c.Enabled
			end)
			refresh()
		end)
	end
end

showAllBtn.MouseButton1Click:Connect(function()
	setVisibility(collectConstraints(), true, "Show All Force Constraints")
	refresh()
end)

hideAllBtn.MouseButton1Click:Connect(function()
	setVisibility(collectConstraints(), false, "Hide All Force Constraints")
	refresh()
end)

refreshBtn.MouseButton1Click:Connect(refresh)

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

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
