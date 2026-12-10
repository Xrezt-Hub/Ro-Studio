-- Built-in Studio Plugin: Collision Groups Editor
-- Manages PhysicsService collision groups, part assignments, and the pair collision matrix.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local PhysicsService = game:GetService("PhysicsService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Model"
local WIDGET_ID = "CleanRoom_CollisionGroups"

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
	input = Color3.fromRGB(30, 30, 32),
	border = Color3.fromRGB(68, 68, 72),
	text = Color3.fromRGB(235, 235, 238),
	muted = Color3.fromRGB(165, 165, 172),
	accent = Color3.fromRGB(0, 122, 204),
	button = Color3.fromRGB(60, 60, 64),
	success = Color3.fromRGB(54, 152, 86),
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
		palette.success = p.Success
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
		warn("[CollisionGroups]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"CollisionGroupsToggle",
	"Manage PhysicsService collision groups and pair collision matrix",
	"",
	"Collision Groups"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	460,
	380,
	340,
	280
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Collision Groups"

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

local topBar = Instance.new("Frame")
topBar.Size = UDim2.new(1, 0, 0, 26)
topBar.BackgroundTransparency = 1
topBar.LayoutOrder = 1
topBar.Parent = root

local nameBox = Instance.new("TextBox")
nameBox.Size = UDim2.new(1, -138, 1, 0)
nameBox.BackgroundColor3 = palette.input
nameBox.BorderColor3 = palette.border
nameBox.BorderSizePixel = 1
nameBox.ClearTextOnFocus = false
nameBox.Font = Enum.Font.SourceSans
nameBox.TextSize = 14
nameBox.TextColor3 = palette.text
nameBox.PlaceholderColor3 = palette.muted
nameBox.PlaceholderText = "New collision group name..."
nameBox.Text = ""
nameBox.TextXAlignment = Enum.TextXAlignment.Left
nameBox.Parent = topBar

local addBtn = Instance.new("TextButton")
addBtn.Size = UDim2.new(0, 64, 1, 0)
addBtn.Position = UDim2.new(1, -134, 0, 0)
addBtn.BackgroundColor3 = palette.accent
addBtn.BorderSizePixel = 0
addBtn.Font = Enum.Font.SourceSansSemibold
addBtn.TextSize = 13
addBtn.TextColor3 = palette.text
addBtn.Text = "Add"
addBtn.Parent = topBar

local refreshBtn = Instance.new("TextButton")
refreshBtn.Size = UDim2.new(0, 64, 1, 0)
refreshBtn.Position = UDim2.new(1, -64, 0, 0)
refreshBtn.BackgroundColor3 = palette.button
refreshBtn.BorderSizePixel = 0
refreshBtn.Font = Enum.Font.SourceSansSemibold
refreshBtn.TextSize = 13
refreshBtn.TextColor3 = palette.text
refreshBtn.Text = "Refresh"
refreshBtn.Parent = topBar

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 18)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSans
statusLabel.TextSize = 13
statusLabel.TextColor3 = palette.muted
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Click matrix cells to toggle pair collisions"
statusLabel.LayoutOrder = 2
statusLabel.Parent = root

local matrixScroll = Instance.new("ScrollingFrame")
matrixScroll.Size = UDim2.new(1, 0, 1, -56)
matrixScroll.BackgroundColor3 = palette.panel
matrixScroll.BorderColor3 = palette.border
matrixScroll.BorderSizePixel = 1
matrixScroll.ScrollBarThickness = 6
matrixScroll.AutomaticCanvasSize = Enum.AutomaticSize.XY
matrixScroll.CanvasSize = UDim2.new(0, 0, 0, 0)
matrixScroll.LayoutOrder = 3
matrixScroll.Parent = root

local function getGroups(): { string }
	local names = {}
	local ok, groups = pcall(function()
		return PhysicsService:GetRegisteredCollisionGroups()
	end)
	if ok and type(groups) == "table" then
		for _, g in ipairs(groups) do
			if type(g) == "table" and type(g.name) == "string" then
				table.insert(names, g.name)
			end
		end
	end
	if #names == 0 then
		table.insert(names, "Default")
	end
	return names
end

local function assignSelectionToGroup(groupName: string)
	local count = 0
	recordHistory("Assign CollisionGroup", function()
		for _, inst in ipairs(Selection:Get()) do
			if inst:IsA("BasePart") then
				inst.CollisionGroup = groupName
				count += 1
			elseif inst:IsA("Model") then
				for _, desc in ipairs(inst:GetDescendants()) do
					if desc:IsA("BasePart") then
						desc.CollisionGroup = groupName
						count += 1
					end
				end
			end
		end
	end)
	statusLabel.Text = string.format("Assigned %d part(s) to '%s'", count, groupName)
end

local function rebuildMatrix()
	for _, child in ipairs(matrixScroll:GetChildren()) do
		child:Destroy()
	end

	local groups = getGroups()
	local labelWidth = 110
	local actionWidth = 104
	local cellSize = 44
	local rowHeight = 28

	-- Column headers
	for colIdx, colName in ipairs(groups) do
		local hdr = Instance.new("TextLabel")
		hdr.Size = UDim2.fromOffset(cellSize, rowHeight)
		hdr.Position = UDim2.fromOffset(labelWidth + actionWidth + (colIdx - 1) * cellSize, 4)
		hdr.BackgroundTransparency = 1
		hdr.Font = Enum.Font.SourceSansBold
		hdr.TextSize = 11
		hdr.TextColor3 = palette.muted
		hdr.TextTruncate = Enum.TextTruncate.AtEnd
		hdr.Text = colName
		hdr.Parent = matrixScroll
	end

	-- Rows
	for rowIdx, rowName in ipairs(groups) do
		local y = 4 + rowIdx * rowHeight

		local rowLbl = Instance.new("TextLabel")
		rowLbl.Size = UDim2.fromOffset(labelWidth - 4, rowHeight - 2)
		rowLbl.Position = UDim2.fromOffset(4, y)
		rowLbl.BackgroundTransparency = 1
		rowLbl.Font = Enum.Font.SourceSansSemibold
		rowLbl.TextSize = 13
		rowLbl.TextColor3 = palette.text
		rowLbl.TextXAlignment = Enum.TextXAlignment.Left
		rowLbl.TextTruncate = Enum.TextTruncate.AtEnd
		rowLbl.Text = rowName
		rowLbl.Parent = matrixScroll

		local assignBtn = Instance.new("TextButton")
		assignBtn.Size = UDim2.fromOffset(50, rowHeight - 6)
		assignBtn.Position = UDim2.fromOffset(labelWidth, y + 3)
		assignBtn.BackgroundColor3 = palette.button
		assignBtn.BorderSizePixel = 0
		assignBtn.Font = Enum.Font.SourceSans
		assignBtn.TextSize = 12
		assignBtn.TextColor3 = palette.text
		assignBtn.Text = "Assign"
		assignBtn.Parent = matrixScroll
		assignBtn.MouseButton1Click:Connect(function()
			assignSelectionToGroup(rowName)
		end)

		if rowName ~= "Default" then
			local delBtn = Instance.new("TextButton")
			delBtn.Size = UDim2.fromOffset(46, rowHeight - 6)
			delBtn.Position = UDim2.fromOffset(labelWidth + 54, y + 3)
			delBtn.BackgroundColor3 = palette.danger
			delBtn.BorderSizePixel = 0
			delBtn.Font = Enum.Font.SourceSans
			delBtn.TextSize = 12
			delBtn.TextColor3 = palette.text
			delBtn.Text = "Del"
			delBtn.Parent = matrixScroll
			delBtn.MouseButton1Click:Connect(function()
				recordHistory("Unregister CollisionGroup", function()
					PhysicsService:UnregisterCollisionGroup(rowName)
				end)
				rebuildMatrix()
			end)
		end

		for colIdx, colName in ipairs(groups) do
			if colIdx >= rowIdx then
				local ok, collidable = pcall(function()
					return PhysicsService:CollisionGroupsAreCollidable(rowName, colName)
				end)
				local isCollidable = if ok then collidable else true

				local cell = Instance.new("TextButton")
				cell.Size = UDim2.fromOffset(cellSize - 4, rowHeight - 4)
				cell.Position = UDim2.fromOffset(labelWidth + actionWidth + (colIdx - 1) * cellSize + 2, y + 2)
				cell.BackgroundColor3 = if isCollidable then palette.success else palette.input
				cell.BorderColor3 = palette.border
				cell.BorderSizePixel = 1
				cell.Font = Enum.Font.SourceSansBold
				cell.TextSize = 12
				cell.TextColor3 = palette.text
				cell.Text = if isCollidable then "ON" else "OFF"
				cell.Parent = matrixScroll

				cell.MouseButton1Click:Connect(function()
					local nextState = not isCollidable
					recordHistory("Toggle Collision Group Pair", function()
						PhysicsService:CollisionGroupSetCollidable(rowName, colName, nextState)
					end)
					rebuildMatrix()
				end)
			end
		end
	end
end

addBtn.MouseButton1Click:Connect(function()
	local groupName = string.gsub(nameBox.Text, "^%s*(.-)%s*$", "%1")
	if groupName == "" then
		statusLabel.Text = "Enter a collision group name"
		return
	end
	recordHistory("Register CollisionGroup", function()
		PhysicsService:RegisterCollisionGroup(groupName)
	end)
	nameBox.Text = ""
	rebuildMatrix()
end)

refreshBtn.MouseButton1Click:Connect(rebuildMatrix)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		rebuildMatrix()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
