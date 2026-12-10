-- Built-in Studio Plugin: 9-Slice Editor
-- Edits ScaleType, SliceCenter, and SliceScale on selected ImageLabel / ImageButton instances.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "UI"
local WIDGET_ID = "CleanRoom_9SliceEditor"

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
	input = Color3.fromRGB(30, 30, 32),
	border = Color3.fromRGB(68, 68, 72),
	text = Color3.fromRGB(235, 235, 238),
	muted = Color3.fromRGB(165, 165, 172),
	accent = Color3.fromRGB(0, 122, 204),
	button = Color3.fromRGB(60, 60, 64),
	guide = Color3.fromRGB(0, 200, 255),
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
		warn("[9SliceEditor]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"9SliceEditorToggle",
	"Edit SliceCenter and SliceScale on selected ImageLabel or ImageButton instances",
	"",
	"9-Slice Editor"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	300,
	390,
	260,
	320
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "9-Slice Editor"

local root = Instance.new("Frame")
root.Size = UDim2.fromScale(1, 1)
root.BackgroundColor3 = palette.bg
root.BorderSizePixel = 0
root.Parent = widget

local rootPad = Instance.new("UIPadding")
rootPad.PaddingTop = UDim.new(0, 8)
rootPad.PaddingBottom = UDim.new(0, 8)
rootPad.PaddingLeft = UDim.new(0, 8)
rootPad.PaddingRight = UDim.new(0, 8)
rootPad.Parent = root

local rootList = Instance.new("UIListLayout")
rootList.Padding = UDim.new(0, 6)
rootList.SortOrder = Enum.SortOrder.LayoutOrder
rootList.Parent = root

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 20)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSansBold
statusLabel.TextSize = 14
statusLabel.TextColor3 = palette.text
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Select an ImageLabel or ImageButton"
statusLabel.LayoutOrder = 1
statusLabel.Parent = root

-- Preview box with 4 slice guide lines
local previewFrame = Instance.new("Frame")
previewFrame.Size = UDim2.new(1, 0, 0, 120)
previewFrame.BackgroundColor3 = palette.panel
previewFrame.BorderColor3 = palette.border
previewFrame.BorderSizePixel = 1
previewFrame.ClipsDescendants = true
previewFrame.LayoutOrder = 2
previewFrame.Parent = root

local previewImage = Instance.new("ImageLabel")
previewImage.Size = UDim2.fromScale(1, 1)
previewImage.BackgroundTransparency = 1
previewImage.ScaleType = Enum.ScaleType.Fit
previewImage.Image = ""
previewImage.Parent = previewFrame

local function makeGuideLine(name: string, size: UDim2): Frame
	local line = Instance.new("Frame")
	line.Name = name
	line.Size = size
	line.BackgroundColor3 = palette.guide
	line.BorderSizePixel = 0
	line.ZIndex = 3
	line.Parent = previewFrame
	return line
end

local lineLeft = makeGuideLine("LeftGuide", UDim2.new(0, 1, 1, 0))
local lineRight = makeGuideLine("RightGuide", UDim2.new(0, 1, 1, 0))
local lineTop = makeGuideLine("TopGuide", UDim2.new(1, 0, 0, 1))
local lineBottom = makeGuideLine("BottomGuide", UDim2.new(1, 0, 0, 1))

local function makeNumberRow(labelText: string, order: number): TextBox
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 24)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = root

	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(0.45, 0, 1, 0)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSans
	lbl.TextSize = 14
	lbl.TextColor3 = palette.text
	lbl.TextXAlignment = Enum.TextXAlignment.Left
	lbl.Text = labelText
	lbl.Parent = row

	local box = Instance.new("TextBox")
	box.Size = UDim2.new(0.55, 0, 1, 0)
	box.Position = UDim2.fromScale(0.45, 0)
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

local minXBox = makeNumberRow("SliceCenter Min.X (Left)", 3)
local minYBox = makeNumberRow("SliceCenter Min.Y (Top)", 4)
local maxXBox = makeNumberRow("SliceCenter Max.X (Right)", 5)
local maxYBox = makeNumberRow("SliceCenter Max.Y (Bottom)", 6)
local scaleBox = makeNumberRow("SliceScale", 7)

local function makeButton(parent: Instance, text: string, primary: boolean, size: UDim2, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = size
	btn.BackgroundColor3 = if primary then palette.accent else palette.button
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

local applyBtn = makeButton(root, "Apply 9-Slice to Selection", true, UDim2.new(1, 0, 0, 28), 8)

local presetRow = Instance.new("Frame")
presetRow.Size = UDim2.new(1, 0, 0, 26)
presetRow.BackgroundTransparency = 1
presetRow.LayoutOrder = 9
presetRow.Parent = root

local presetLayout = Instance.new("UIListLayout")
presetLayout.FillDirection = Enum.FillDirection.Horizontal
presetLayout.Padding = UDim.new(0, 4)
presetLayout.SortOrder = Enum.SortOrder.LayoutOrder
presetLayout.Parent = presetRow

local preset8Btn = makeButton(presetRow, "8px", false, UDim2.new(0.24, 0, 1, 0), 1)
local preset16Btn = makeButton(presetRow, "16px", false, UDim2.new(0.24, 0, 1, 0), 2)
local preset32Btn = makeButton(presetRow, "32px", false, UDim2.new(0.24, 0, 1, 0), 3)
local resetBtn = makeButton(presetRow, "Reset", false, UDim2.new(0.24, 0, 1, 0), 4)

local function getSelectedImages(): { GuiObject }
	local result = {}
	for _, inst in ipairs(Selection:Get()) do
		if inst:IsA("ImageLabel") or inst:IsA("ImageButton") then
			table.insert(result, inst)
		end
	end
	return result
end

local function updatePreviewGuides(minX: number, minY: number, maxX: number, maxY: number)
	local refSize = math.max(maxX + minX, maxY + minY, 64)
	local lx = math.clamp(minX / refSize, 0, 1)
	local rx = math.clamp(maxX / refSize, 0, 1)
	local ty = math.clamp(minY / refSize, 0, 1)
	local by = math.clamp(maxY / refSize, 0, 1)
	lineLeft.Position = UDim2.fromScale(lx, 0)
	lineRight.Position = UDim2.fromScale(rx, 0)
	lineTop.Position = UDim2.fromScale(0, ty)
	lineBottom.Position = UDim2.fromScale(0, by)
end

local function refreshFromSelection()
	local images = getSelectedImages()
	if #images == 0 then
		statusLabel.Text = "Select an ImageLabel or ImageButton"
		previewImage.Image = ""
		updatePreviewGuides(0, 0, 64, 64)
		return
	end

	local primary = images[1] :: any
	statusLabel.Text = if #images == 1
		then string.format("Editing: %s (%s)", primary.Name, primary.ClassName)
		else string.format("Editing %d image instances", #images)

	local rect: Rect = primary.SliceCenter
	minXBox.Text = tostring(rect.Min.X)
	minYBox.Text = tostring(rect.Min.Y)
	maxXBox.Text = tostring(rect.Max.X)
	maxYBox.Text = tostring(rect.Max.Y)
	scaleBox.Text = string.format("%.3f", primary.SliceScale)
	previewImage.Image = primary.Image
	updatePreviewGuides(rect.Min.X, rect.Min.Y, rect.Max.X, rect.Max.Y)
end

local function applyValues(minX: number, minY: number, maxX: number, maxY: number, sliceScale: number)
	local images = getSelectedImages()
	if #images == 0 then
		statusLabel.Text = "Nothing selected (ImageLabel/ImageButton required)"
		return
	end

	local clampedMinX = math.max(0, minX)
	local clampedMinY = math.max(0, minY)
	local clampedMaxX = math.max(clampedMinX, maxX)
	local clampedMaxY = math.max(clampedMinY, maxY)
	local clampedScale = math.max(0.001, sliceScale)

	recordHistory("Edit 9-Slice", function()
		for _, img in ipairs(images) do
			local target = img :: any
			target.ScaleType = Enum.ScaleType.Slice
			target.SliceCenter = Rect.new(clampedMinX, clampedMinY, clampedMaxX, clampedMaxY)
			target.SliceScale = clampedScale
		end
	end)

	updatePreviewGuides(clampedMinX, clampedMinY, clampedMaxX, clampedMaxY)
	refreshFromSelection()
end

applyBtn.MouseButton1Click:Connect(function()
	local minX = tonumber(minXBox.Text) or 0
	local minY = tonumber(minYBox.Text) or 0
	local maxX = tonumber(maxXBox.Text) or 0
	local maxY = tonumber(maxYBox.Text) or 0
	local sliceScale = tonumber(scaleBox.Text) or 1
	applyValues(minX, minY, maxX, maxY, sliceScale)
end)

local function applyInsetPreset(inset: number)
	local images = getSelectedImages()
	local baseW, baseH = 64, 64
	if #images > 0 then
		local primary = images[1] :: any
		if primary.ImageRectSize.X > 0 and primary.ImageRectSize.Y > 0 then
			baseW = primary.ImageRectSize.X
			baseH = primary.ImageRectSize.Y
		end
	end
	applyValues(inset, inset, math.max(inset, baseW - inset), math.max(inset, baseH - inset), 1)
end

preset8Btn.MouseButton1Click:Connect(function()
	applyInsetPreset(8)
end)
preset16Btn.MouseButton1Click:Connect(function()
	applyInsetPreset(16)
end)
preset32Btn.MouseButton1Click:Connect(function()
	applyInsetPreset(32)
end)
resetBtn.MouseButton1Click:Connect(function()
	local images = getSelectedImages()
	if #images == 0 then
		return
	end
	recordHistory("Reset 9-Slice", function()
		for _, img in ipairs(images) do
			local target = img :: any
			target.SliceCenter = Rect.new(0, 0, 0, 0)
			target.SliceScale = 1
		end
	end)
	refreshFromSelection()
end)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshFromSelection()
	end
end))
table.insert(connections, Selection.SelectionChanged:Connect(function()
	if widget.Enabled then
		refreshFromSelection()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)

refreshFromSelection()
