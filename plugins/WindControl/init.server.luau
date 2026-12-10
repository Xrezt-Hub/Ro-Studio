-- Built-in Studio Plugin: Wind Control
-- Edits workspace.GlobalWind X/Y/Z vector with presets and reset.

local ChangeHistoryService = game:GetService("ChangeHistoryService")

local TOOLBAR_NAME = "View"
local WIDGET_ID = "CleanRoom_WindControl"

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
		warn("[WindControl]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"WindControlToggle",
	"Edit workspace.GlobalWind vector with presets and reset",
	"",
	"Wind"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	280,
	310,
	240,
	260
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Wind Control"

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

local speedLabel = Instance.new("TextLabel")
speedLabel.Size = UDim2.new(1, 0, 0, 20)
speedLabel.BackgroundTransparency = 1
speedLabel.Font = Enum.Font.SourceSansBold
speedLabel.TextSize = 14
speedLabel.TextColor3 = palette.text
speedLabel.TextXAlignment = Enum.TextXAlignment.Left
speedLabel.Text = "GlobalWind Speed: 0.00 studs/s"
speedLabel.LayoutOrder = 1
speedLabel.Parent = root

local function makeAxisRow(labelText: string, order: number): TextBox
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 26)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = root

	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(0.35, 0, 1, 0)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSansSemibold
	lbl.TextSize = 14
	lbl.TextColor3 = palette.text
	lbl.TextXAlignment = Enum.TextXAlignment.Left
	lbl.Text = labelText
	lbl.Parent = row

	local box = Instance.new("TextBox")
	box.Size = UDim2.new(0.65, 0, 1, 0)
	box.Position = UDim2.fromScale(0.35, 0)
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

local xBox = makeAxisRow("Wind X", 2)
local yBox = makeAxisRow("Wind Y", 3)
local zBox = makeAxisRow("Wind Z", 4)

local applyBtn = Instance.new("TextButton")
applyBtn.Size = UDim2.new(1, 0, 0, 28)
applyBtn.BackgroundColor3 = palette.accent
applyBtn.BorderSizePixel = 0
applyBtn.Font = Enum.Font.SourceSansBold
applyBtn.TextSize = 14
applyBtn.TextColor3 = palette.text
applyBtn.Text = "Apply GlobalWind"
applyBtn.LayoutOrder = 5
applyBtn.Parent = root

local presetHeader = Instance.new("TextLabel")
presetHeader.Size = UDim2.new(1, 0, 0, 18)
presetHeader.BackgroundTransparency = 1
presetHeader.Font = Enum.Font.SourceSansSemibold
presetHeader.TextSize = 13
presetHeader.TextColor3 = palette.muted
presetHeader.TextXAlignment = Enum.TextXAlignment.Left
presetHeader.Text = "Presets"
presetHeader.LayoutOrder = 6
presetHeader.Parent = root

local presetRow = Instance.new("Frame")
presetRow.Size = UDim2.new(1, 0, 0, 26)
presetRow.BackgroundTransparency = 1
presetRow.LayoutOrder = 7
presetRow.Parent = root

local presetLayout = Instance.new("UIListLayout")
presetLayout.FillDirection = Enum.FillDirection.Horizontal
presetLayout.Padding = UDim.new(0, 4)
presetLayout.SortOrder = Enum.SortOrder.LayoutOrder
presetLayout.Parent = presetRow

local PRESETS = {
	{ name = "Breeze", wind = Vector3.new(6, 0, 3) },
	{ name = "Gust", wind = Vector3.new(18, 2, 10) },
	{ name = "Gale", wind = Vector3.new(40, 4, -15) },
	{ name = "Updraft", wind = Vector3.new(0, 25, 0) },
}

local resetBtn = Instance.new("TextButton")
resetBtn.Size = UDim2.new(1, 0, 0, 26)
resetBtn.BackgroundColor3 = palette.danger
resetBtn.BorderSizePixel = 0
resetBtn.Font = Enum.Font.SourceSansSemibold
resetBtn.TextSize = 13
resetBtn.TextColor3 = palette.text
resetBtn.Text = "Reset to Calm (0, 0, 0)"
resetBtn.LayoutOrder = 8
resetBtn.Parent = root

local function syncFromWorkspace()
	local wind = workspace.GlobalWind
	xBox.Text = string.format("%.2f", wind.X)
	yBox.Text = string.format("%.2f", wind.Y)
	zBox.Text = string.format("%.2f", wind.Z)
	speedLabel.Text = string.format("GlobalWind Speed: %.2f studs/s", wind.Magnitude)
end

local function setWind(vec: Vector3, actionName: string)
	recordHistory(actionName, function()
		workspace.GlobalWind = vec
	end)
	syncFromWorkspace()
end

for idx, preset in ipairs(PRESETS) do
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(1 / #PRESETS, -3, 1, 0)
	btn.BackgroundColor3 = palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 12
	btn.TextColor3 = palette.text
	btn.Text = preset.name
	btn.LayoutOrder = idx
	btn.Parent = presetRow
	btn.MouseButton1Click:Connect(function()
		setWind(preset.wind, "Set Wind Preset " .. preset.name)
	end)
end

applyBtn.MouseButton1Click:Connect(function()
	local x = tonumber(xBox.Text) or 0
	local y = tonumber(yBox.Text) or 0
	local z = tonumber(zBox.Text) or 0
	setWind(Vector3.new(x, y, z), "Edit GlobalWind")
end)

resetBtn.MouseButton1Click:Connect(function()
	setWind(Vector3.zero, "Reset GlobalWind")
end)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		syncFromWorkspace()
	end
end))
table.insert(connections, workspace:GetPropertyChangedSignal("GlobalWind"):Connect(function()
	if widget.Enabled then
		syncFromWorkspace()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)

syncFromWorkspace()
