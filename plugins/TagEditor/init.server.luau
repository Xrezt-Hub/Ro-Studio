-- Built-in Studio Plugin: Tag Editor
-- Manages CollectionService tags on selected instances: add, remove, filter, and select tagged objects.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local CollectionService = game:GetService("CollectionService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "View"
local WIDGET_ID = "CleanRoom_TagEditor"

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
		warn("[TagEditor]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"TagEditorToggle",
	"Manage CollectionService tags on selected instances",
	"",
	"Tag Editor"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	340,
	420,
	260,
	300
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Tag Editor"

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

local addRow = Instance.new("Frame")
addRow.Size = UDim2.new(1, 0, 0, 26)
addRow.BackgroundTransparency = 1
addRow.LayoutOrder = 1
addRow.Parent = root

local newTagBox = Instance.new("TextBox")
newTagBox.Size = UDim2.new(1, -74, 1, 0)
newTagBox.BackgroundColor3 = palette.input
newTagBox.BorderColor3 = palette.border
newTagBox.BorderSizePixel = 1
newTagBox.ClearTextOnFocus = false
newTagBox.Font = Enum.Font.SourceSans
newTagBox.TextSize = 14
newTagBox.TextColor3 = palette.text
newTagBox.PlaceholderColor3 = palette.muted
newTagBox.PlaceholderText = "Add tag to selection..."
newTagBox.Text = ""
newTagBox.TextXAlignment = Enum.TextXAlignment.Left
newTagBox.Parent = addRow

local addTagBtn = Instance.new("TextButton")
addTagBtn.Size = UDim2.new(0, 70, 1, 0)
addTagBtn.Position = UDim2.new(1, -70, 0, 0)
addTagBtn.BackgroundColor3 = palette.accent
addTagBtn.BorderSizePixel = 0
addTagBtn.Font = Enum.Font.SourceSansSemibold
addTagBtn.TextSize = 13
addTagBtn.TextColor3 = palette.text
addTagBtn.Text = "+ Add"
addTagBtn.Parent = addRow

local filterBox = Instance.new("TextBox")
filterBox.Size = UDim2.new(1, 0, 0, 24)
filterBox.BackgroundColor3 = palette.input
filterBox.BorderColor3 = palette.border
filterBox.BorderSizePixel = 1
filterBox.ClearTextOnFocus = false
filterBox.Font = Enum.Font.SourceSans
filterBox.TextSize = 13
filterBox.TextColor3 = palette.text
filterBox.PlaceholderColor3 = palette.muted
filterBox.PlaceholderText = "Filter tags..."
filterBox.Text = ""
filterBox.TextXAlignment = Enum.TextXAlignment.Left
filterBox.LayoutOrder = 2
filterBox.Parent = root

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 18)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSans
statusLabel.TextSize = 12
statusLabel.TextColor3 = palette.muted
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "0 selected"
statusLabel.LayoutOrder = 3
statusLabel.Parent = root

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -86)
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

local function getAllPlaceTags(): { string }
	local ok, tags = pcall(function()
		return CollectionService:GetAllTags()
	end)
	if ok and type(tags) == "table" then
		table.sort(tags)
		return tags
	end
	return {}
end

local function selectionHasTag(sel: { Instance }, tag: string): (number, number)
	local withTag = 0
	for _, inst in ipairs(sel) do
		if CollectionService:HasTag(inst, tag) then
			withTag += 1
		end
	end
	return withTag, #sel
end

local function refresh()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local sel = Selection:Get()
	local tags = getAllPlaceTags()
	local query = string.lower(filterBox.Text)

	statusLabel.Text = string.format("%d selected | %d tag(s) in place", #sel, #tags)

	local order = 0
	for _, tag in ipairs(tags) do
		if query == "" or string.find(string.lower(tag), query, 1, true) then
			order += 1
			local withTag, totalSel = selectionHasTag(sel, tag)
			local allTagged = totalSel > 0 and withTag == totalSel
			local someTagged = withTag > 0 and withTag < totalSel
			local taggedInstances = CollectionService:GetTagged(tag)

			local row = Instance.new("Frame")
			row.Size = UDim2.new(1, -8, 0, 26)
			row.BackgroundColor3 = palette.bg
			row.BorderSizePixel = 0
			row.LayoutOrder = order
			row.Parent = scroll

			local toggleTagBtn = Instance.new("TextButton")
			toggleTagBtn.Size = UDim2.new(0, 24, 0, 20)
			toggleTagBtn.Position = UDim2.fromOffset(3, 3)
			toggleTagBtn.BackgroundColor3 = if allTagged
				then palette.success
				elseif someTagged then palette.accent
				else palette.button
			toggleTagBtn.BorderSizePixel = 0
			toggleTagBtn.Font = Enum.Font.SourceSansBold
			toggleTagBtn.TextSize = 12
			toggleTagBtn.TextColor3 = palette.text
			toggleTagBtn.Text = if allTagged then "✓" elseif someTagged then "-" else ""
			toggleTagBtn.Parent = row
			toggleTagBtn.MouseButton1Click:Connect(function()
				if #sel == 0 then
					return
				end
				recordHistory("Toggle Tag " .. tag, function()
					if allTagged then
						for _, inst in ipairs(sel) do
							CollectionService:RemoveTag(inst, tag)
						end
					else
						for _, inst in ipairs(sel) do
							CollectionService:AddTag(inst, tag)
						end
					end
				end)
				refresh()
			end)

			local lbl = Instance.new("TextLabel")
			lbl.Size = UDim2.new(1, -94, 1, 0)
			lbl.Position = UDim2.fromOffset(32, 0)
			lbl.BackgroundTransparency = 1
			lbl.Font = Enum.Font.SourceSans
			lbl.TextSize = 13
			lbl.TextColor3 = palette.text
			lbl.TextXAlignment = Enum.TextXAlignment.Left
			lbl.TextTruncate = Enum.TextTruncate.AtEnd
			lbl.Text = string.format("%s (%d)", tag, #taggedInstances)
			lbl.Parent = row

			local selectAllBtn = Instance.new("TextButton")
			selectAllBtn.Size = UDim2.new(0, 56, 0, 20)
			selectAllBtn.Position = UDim2.new(1, -58, 0, 3)
			selectAllBtn.BackgroundColor3 = palette.button
			selectAllBtn.BorderSizePixel = 0
			selectAllBtn.Font = Enum.Font.SourceSans
			selectAllBtn.TextSize = 11
			selectAllBtn.TextColor3 = palette.text
			selectAllBtn.Text = "Select"
			selectAllBtn.Parent = row
			selectAllBtn.MouseButton1Click:Connect(function()
				Selection:Set(CollectionService:GetTagged(tag))
			end)
		end
	end
end

local function addTagToSelection()
	local tag = string.gsub(newTagBox.Text, "^%s*(.-)%s*$", "%1")
	local sel = Selection:Get()
	if tag == "" or #sel == 0 then
		statusLabel.Text = "Enter a tag name and select at least 1 instance"
		return
	end
	recordHistory("Add Tag " .. tag, function()
		for _, inst in ipairs(sel) do
			CollectionService:AddTag(inst, tag)
		end
	end)
	newTagBox.Text = ""
	refresh()
end

addTagBtn.MouseButton1Click:Connect(addTagToSelection)
newTagBox.FocusLost:Connect(function(enterPressed)
	if enterPressed then
		addTagToSelection()
	end
end)
filterBox:GetPropertyChangedSignal("Text"):Connect(refresh)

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
