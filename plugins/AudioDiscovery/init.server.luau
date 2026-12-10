-- Built-in Studio Plugin: Audio Discovery
-- Lists and previews Sound instances in the place and inserts new Sound instances by AssetId.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")
local SoundService = game:GetService("SoundService")

local TOOLBAR_NAME = "Audio"
local WIDGET_ID = "CleanRoom_AudioDiscovery"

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
		warn("[AudioDiscovery]", err)
	end
end

local function normalizeAssetId(raw: string): string
	local trimmed = string.gsub(raw, "^%s*(.-)%s*$", "%1")
	if trimmed == "" then
		return ""
	end
	if string.match(trimmed, "^%d+$") then
		return "rbxassetid://" .. trimmed
	end
	return trimmed
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"AudioDiscoveryToggle",
	"Browse and preview Sound instances in the place or insert by AssetId",
	"",
	"Audio Discovery"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	360,
	420,
	280,
	300
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Audio Discovery"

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

-- Insert by AssetId bar
local insertRow = Instance.new("Frame")
insertRow.Size = UDim2.new(1, 0, 0, 26)
insertRow.BackgroundTransparency = 1
insertRow.LayoutOrder = 1
insertRow.Parent = root

local assetBox = Instance.new("TextBox")
assetBox.Size = UDim2.new(1, -124, 1, 0)
assetBox.BackgroundColor3 = palette.input
assetBox.BorderColor3 = palette.border
assetBox.BorderSizePixel = 1
assetBox.ClearTextOnFocus = false
assetBox.Font = Enum.Font.SourceSans
assetBox.TextSize = 14
assetBox.TextColor3 = palette.text
assetBox.PlaceholderColor3 = palette.muted
assetBox.PlaceholderText = "AssetId (e.g. 123456789)"
assetBox.Text = ""
assetBox.TextXAlignment = Enum.TextXAlignment.Left
assetBox.Parent = insertRow

local insertBtn = Instance.new("TextButton")
insertBtn.Size = UDim2.new(0, 58, 1, 0)
insertBtn.Position = UDim2.new(1, -120, 0, 0)
insertBtn.BackgroundColor3 = palette.accent
insertBtn.BorderSizePixel = 0
insertBtn.Font = Enum.Font.SourceSansSemibold
insertBtn.TextSize = 13
insertBtn.TextColor3 = palette.text
insertBtn.Text = "Insert"
insertBtn.Parent = insertRow

local stopBtn = Instance.new("TextButton")
stopBtn.Size = UDim2.new(0, 58, 1, 0)
stopBtn.Position = UDim2.new(1, -58, 0, 0)
stopBtn.BackgroundColor3 = palette.danger
stopBtn.BorderSizePixel = 0
stopBtn.Font = Enum.Font.SourceSansSemibold
stopBtn.TextSize = 13
stopBtn.TextColor3 = palette.text
stopBtn.Text = "Stop"
stopBtn.Parent = insertRow

-- Filter + Refresh bar
local filterRow = Instance.new("Frame")
filterRow.Size = UDim2.new(1, 0, 0, 26)
filterRow.BackgroundTransparency = 1
filterRow.LayoutOrder = 2
filterRow.Parent = root

local filterBox = Instance.new("TextBox")
filterBox.Size = UDim2.new(1, -74, 1, 0)
filterBox.BackgroundColor3 = palette.input
filterBox.BorderColor3 = palette.border
filterBox.BorderSizePixel = 1
filterBox.ClearTextOnFocus = false
filterBox.Font = Enum.Font.SourceSans
filterBox.TextSize = 14
filterBox.TextColor3 = palette.text
filterBox.PlaceholderColor3 = palette.muted
filterBox.PlaceholderText = "Filter sounds by name or SoundId..."
filterBox.Text = ""
filterBox.TextXAlignment = Enum.TextXAlignment.Left
filterBox.Parent = filterRow

local refreshBtn = Instance.new("TextButton")
refreshBtn.Size = UDim2.new(0, 70, 1, 0)
refreshBtn.Position = UDim2.new(1, -70, 0, 0)
refreshBtn.BackgroundColor3 = palette.button
refreshBtn.BorderSizePixel = 0
refreshBtn.Font = Enum.Font.SourceSansSemibold
refreshBtn.TextSize = 13
refreshBtn.TextColor3 = palette.text
refreshBtn.Text = "Refresh"
refreshBtn.Parent = filterRow

local summaryLabel = Instance.new("TextLabel")
summaryLabel.Size = UDim2.new(1, 0, 0, 18)
summaryLabel.BackgroundTransparency = 1
summaryLabel.Font = Enum.Font.SourceSans
summaryLabel.TextSize = 13
summaryLabel.TextColor3 = palette.muted
summaryLabel.TextXAlignment = Enum.TextXAlignment.Left
summaryLabel.Text = "0 Sound instances found"
summaryLabel.LayoutOrder = 3
summaryLabel.Parent = root

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -88)
scroll.BackgroundColor3 = palette.panel
scroll.BorderColor3 = palette.border
scroll.BorderSizePixel = 1
scroll.ScrollBarThickness = 6
scroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
scroll.CanvasSize = UDim2.new(0, 0, 0, 0)
scroll.LayoutOrder = 4
scroll.Parent = root

local scrollList = Instance.new("UIListLayout")
scrollList.Padding = UDim.new(0, 4)
scrollList.SortOrder = Enum.SortOrder.LayoutOrder
scrollList.Parent = scroll

local previewSound: Sound? = nil

local function stopPreview()
	if previewSound then
		pcall(function()
			previewSound:Stop()
			previewSound:Destroy()
		end)
		previewSound = nil
	end
end

local function playPreview(soundId: string, volume: number?)
	stopPreview()
	if soundId == "" then
		return
	end
	local s = Instance.new("Sound")
	s.Name = "_StudioAudioDiscoveryPreview"
	s.Archivable = false
	s.SoundId = soundId
	s.Volume = volume or 0.5
	s.Parent = SoundService
	previewSound = s
	pcall(function()
		s:Play()
	end)
end

local function refreshList()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local query = string.lower(filterBox.Text)
	local count = 0
	for _, inst in ipairs(game:GetDescendants()) do
		if inst:IsA("Sound") and inst ~= previewSound then
			local hay = string.lower(inst.Name .. " " .. inst.SoundId)
			if query == "" or string.find(hay, query, 1, true) then
				count += 1
				local row = Instance.new("Frame")
				row.Size = UDim2.new(1, -8, 0, 38)
				row.BackgroundColor3 = palette.bg
				row.BorderSizePixel = 0
				row.LayoutOrder = count
				row.Parent = scroll

				local title = Instance.new("TextLabel")
				title.Size = UDim2.new(1, -118, 0, 18)
				title.Position = UDim2.fromOffset(6, 2)
				title.BackgroundTransparency = 1
				title.Font = Enum.Font.SourceSansSemibold
				title.TextSize = 13
				title.TextColor3 = palette.text
				title.TextXAlignment = Enum.TextXAlignment.Left
				title.TextTruncate = Enum.TextTruncate.AtEnd
				title.Text = inst.Name
				title.Parent = row

				local sub = Instance.new("TextLabel")
				sub.Size = UDim2.new(1, -118, 0, 16)
				sub.Position = UDim2.fromOffset(6, 20)
				sub.BackgroundTransparency = 1
				sub.Font = Enum.Font.SourceSans
				sub.TextSize = 12
				sub.TextColor3 = palette.muted
				sub.TextXAlignment = Enum.TextXAlignment.Left
				sub.TextTruncate = Enum.TextTruncate.AtEnd
				sub.Text = if inst.SoundId ~= "" then inst.SoundId else "(empty SoundId)"
				sub.Parent = row

				local playBtn = Instance.new("TextButton")
				playBtn.Size = UDim2.new(0, 50, 0, 24)
				playBtn.Position = UDim2.new(1, -110, 0.5, -12)
				playBtn.BackgroundColor3 = palette.accent
				playBtn.BorderSizePixel = 0
				playBtn.Font = Enum.Font.SourceSansSemibold
				playBtn.TextSize = 12
				playBtn.TextColor3 = palette.text
				playBtn.Text = "Play"
				playBtn.Parent = row
				playBtn.MouseButton1Click:Connect(function()
					playPreview(inst.SoundId, inst.Volume)
				end)

				local selectBtn = Instance.new("TextButton")
				selectBtn.Size = UDim2.new(0, 52, 0, 24)
				selectBtn.Position = UDim2.new(1, -56, 0.5, -12)
				selectBtn.BackgroundColor3 = palette.button
				selectBtn.BorderSizePixel = 0
				selectBtn.Font = Enum.Font.SourceSans
				selectBtn.TextSize = 12
				selectBtn.TextColor3 = palette.text
				selectBtn.Text = "Select"
				selectBtn.Parent = row
				selectBtn.MouseButton1Click:Connect(function()
					Selection:Set({ inst })
				end)
			end
		end
	end

	summaryLabel.Text = string.format("%d Sound instance(s) shown", count)
end

insertBtn.MouseButton1Click:Connect(function()
	local soundId = normalizeAssetId(assetBox.Text)
	if soundId == "" then
		summaryLabel.Text = "Enter a valid AssetId first"
		return
	end

	local created: Sound? = nil
	recordHistory("Insert Sound", function()
		local targetParent: Instance = SoundService
		local sel = Selection:Get()
		if #sel > 0 then
			targetParent = sel[1]
		end
		local s = Instance.new("Sound")
		s.Name = "Sound"
		s.SoundId = soundId
		s.Parent = targetParent
		created = s
	end)

	if created then
		Selection:Set({ created })
	end
	refreshList()
end)

stopBtn.MouseButton1Click:Connect(stopPreview)
refreshBtn.MouseButton1Click:Connect(refreshList)
filterBox:GetPropertyChangedSignal("Text"):Connect(refreshList)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshList()
	else
		stopPreview()
	end
end))

plugin.Unloading:Connect(function()
	stopPreview()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
