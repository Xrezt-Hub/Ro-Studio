-- Built-in Studio Plugin: Style Editor
-- Inspects and creates StyleSheet, StyleRule, and StyleLink instances in the DataModel.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "UI"
local WIDGET_ID = "CleanRoom_StyleEditor"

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
		warn("[StyleEditor]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"StyleEditorToggle",
	"Inspect and create StyleSheet, StyleRule, and StyleLink instances",
	"",
	"Style Editor"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	380,
	430,
	280,
	320
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Style Editor"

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

local actionRow = Instance.new("Frame")
actionRow.Size = UDim2.new(1, 0, 0, 26)
actionRow.BackgroundTransparency = 1
actionRow.LayoutOrder = 1
actionRow.Parent = root

local actionLayout = Instance.new("UIListLayout")
actionLayout.FillDirection = Enum.FillDirection.Horizontal
actionLayout.Padding = UDim.new(0, 4)
actionLayout.SortOrder = Enum.SortOrder.LayoutOrder
actionLayout.Parent = actionRow

local function makeBtn(text: string, widthScale: number, primary: boolean, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(widthScale, -3, 1, 0)
	btn.BackgroundColor3 = if primary then palette.accent else palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 12
	btn.TextColor3 = palette.text
	btn.Text = text
	btn.LayoutOrder = order
	btn.Parent = actionRow
	return btn
end

local newSheetBtn = makeBtn("+ StyleSheet", 0.34, true, 1)
local newRuleBtn = makeBtn("+ StyleRule", 0.34, false, 2)
local linkBtn = makeBtn("Attach Link", 0.32, false, 3)

local selectorBox = Instance.new("TextBox")
selectorBox.Size = UDim2.new(1, 0, 0, 24)
selectorBox.BackgroundColor3 = palette.input
selectorBox.BorderColor3 = palette.border
selectorBox.BorderSizePixel = 1
selectorBox.ClearTextOnFocus = false
selectorBox.Font = Enum.Font.Code
selectorBox.TextSize = 13
selectorBox.TextColor3 = palette.text
selectorBox.PlaceholderColor3 = palette.muted
selectorBox.PlaceholderText = "Selector for new StyleRule (e.g. TextButton, .Primary)"
selectorBox.Text = "TextButton"
selectorBox.TextXAlignment = Enum.TextXAlignment.Left
selectorBox.LayoutOrder = 2
selectorBox.Parent = root

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 18)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSans
statusLabel.TextSize = 12
statusLabel.TextColor3 = palette.muted
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Scanning StyleSheets..."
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

local selectedSheet: Instance? = nil

local function refresh()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local sheets = {}
	for _, inst in ipairs(game:GetDescendants()) do
		if inst:IsA("StyleSheet") then
			table.insert(sheets, inst)
		end
	end

	statusLabel.Text = string.format("%d StyleSheet(s) in place", #sheets)
	if not selectedSheet or not selectedSheet.Parent then
		selectedSheet = sheets[1]
	end

	local order = 0
	for _, sheet in ipairs(sheets) do
		order += 1
		local sheetBtn = Instance.new("TextButton")
		sheetBtn.Size = UDim2.new(1, -8, 0, 26)
		sheetBtn.BackgroundColor3 = if sheet == selectedSheet then palette.accent else palette.bg
		sheetBtn.BorderSizePixel = 0
		sheetBtn.Font = Enum.Font.SourceSansBold
		sheetBtn.TextSize = 13
		sheetBtn.TextColor3 = palette.text
		sheetBtn.TextXAlignment = Enum.TextXAlignment.Left
		sheetBtn.TextTruncate = Enum.TextTruncate.AtEnd
		sheetBtn.Text = " [StyleSheet] " .. sheet:GetFullName()
		sheetBtn.LayoutOrder = order
		sheetBtn.Parent = scroll
		sheetBtn.MouseButton1Click:Connect(function()
			selectedSheet = sheet
			Selection:Set({ sheet })
			refresh()
		end)

		for _, child in ipairs(sheet:GetChildren()) do
			if child:IsA("StyleRule") then
				order += 1
				local ruleBtn = Instance.new("TextButton")
				ruleBtn.Size = UDim2.new(1, -20, 0, 22)
				ruleBtn.BackgroundTransparency = 1
				ruleBtn.Font = Enum.Font.Code
				ruleBtn.TextSize = 12
				ruleBtn.TextColor3 = palette.muted
				ruleBtn.TextXAlignment = Enum.TextXAlignment.Left
				ruleBtn.TextTruncate = Enum.TextTruncate.AtEnd
				local selector = ""
				pcall(function()
					selector = (child :: any).Selector
				end)
				ruleBtn.Text = string.format("   Rule: %s (%s)", child.Name, selector)
				ruleBtn.LayoutOrder = order
				ruleBtn.Parent = scroll
				ruleBtn.MouseButton1Click:Connect(function()
					Selection:Set({ child })
				end)
			end
		end
	end
end

newSheetBtn.MouseButton1Click:Connect(function()
	local created: Instance? = nil
	recordHistory("Create StyleSheet", function()
		local sheet = Instance.new("StyleSheet")
		sheet.Name = "StyleSheet"
		sheet.Parent = ReplicatedStorage
		created = sheet
	end)
	if created then
		selectedSheet = created
		Selection:Set({ created })
	end
	refresh()
end)

newRuleBtn.MouseButton1Click:Connect(function()
	local parentSheet = selectedSheet
	if not parentSheet or not parentSheet.Parent then
		for _, inst in ipairs(Selection:Get()) do
			if inst:IsA("StyleSheet") then
				parentSheet = inst
				break
			end
		end
	end
	if not parentSheet then
		statusLabel.Text = "Create or select a StyleSheet first"
		return
	end

	local selector = string.gsub(selectorBox.Text, "^%s*(.-)%s*$", "%1")
	if selector == "" then
		selector = "GuiObject"
	end

	local created: Instance? = nil
	recordHistory("Create StyleRule", function()
		local rule = Instance.new("StyleRule")
		rule.Name = selector
		pcall(function()
			(rule :: any).Selector = selector
		end)
		rule.Parent = parentSheet
		created = rule
	end)
	if created then
		Selection:Set({ created })
	end
	refresh()
end)

linkBtn.MouseButton1Click:Connect(function()
	if not selectedSheet or not selectedSheet.Parent then
		statusLabel.Text = "Select a StyleSheet first"
		return
	end
	local attached = 0
	recordHistory("Attach StyleLink", function()
		for _, inst in ipairs(Selection:Get()) do
			if inst:IsA("GuiBase2d") or inst:IsA("LayerCollector") then
				local link = inst:FindFirstChildOfClass("StyleLink") or Instance.new("StyleLink")
				pcall(function()
					(link :: any).StyleSheet = selectedSheet
				end)
				link.Parent = inst
				attached += 1
			end
		end
	end)
	statusLabel.Text = string.format("Attached StyleLink to %d GUI container(s)", attached)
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

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
