-- Built-in Studio Plugin: Find In Place
-- Searches across all LuaSourceContainer scripts with match counts, line previews, and jump-to-script.

local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Script"
local WIDGET_ID = "CleanRoom_FindInPlace"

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

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"FindInPlaceToggle",
	"Search text across all scripts in the place",
	"",
	"Find In Place"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Bottom,
	false,
	false,
	520,
	320,
	320,
	220
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Find In Place"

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

local bar = Instance.new("Frame")
bar.Size = UDim2.new(1, 0, 0, 28)
bar.BackgroundTransparency = 1
bar.LayoutOrder = 1
bar.Parent = root

local queryBox = Instance.new("TextBox")
queryBox.Size = UDim2.new(1, -186, 1, 0)
queryBox.BackgroundColor3 = palette.input
queryBox.BorderColor3 = palette.border
queryBox.BorderSizePixel = 1
queryBox.ClearTextOnFocus = false
queryBox.Font = Enum.Font.SourceSans
queryBox.TextSize = 14
queryBox.TextColor3 = palette.text
queryBox.PlaceholderColor3 = palette.muted
queryBox.PlaceholderText = "Search across all scripts..."
queryBox.Text = ""
queryBox.TextXAlignment = Enum.TextXAlignment.Left
queryBox.Parent = bar

local matchCase = false
local usePattern = false

local caseBtn = Instance.new("TextButton")
caseBtn.Size = UDim2.new(0, 44, 1, 0)
caseBtn.Position = UDim2.new(1, -182, 0, 0)
caseBtn.BackgroundColor3 = palette.button
caseBtn.BorderSizePixel = 0
caseBtn.Font = Enum.Font.SourceSansBold
caseBtn.TextSize = 13
caseBtn.TextColor3 = palette.text
caseBtn.Text = "Aa"
caseBtn.Parent = bar

local patternBtn = Instance.new("TextButton")
patternBtn.Size = UDim2.new(0, 56, 1, 0)
patternBtn.Position = UDim2.new(1, -134, 0, 0)
patternBtn.BackgroundColor3 = palette.button
patternBtn.BorderSizePixel = 0
patternBtn.Font = Enum.Font.SourceSansBold
patternBtn.TextSize = 12
patternBtn.TextColor3 = palette.text
patternBtn.Text = "Pattern"
patternBtn.Parent = bar

local searchBtn = Instance.new("TextButton")
searchBtn.Size = UDim2.new(0, 72, 1, 0)
searchBtn.Position = UDim2.new(1, -72, 0, 0)
searchBtn.BackgroundColor3 = palette.accent
searchBtn.BorderSizePixel = 0
searchBtn.Font = Enum.Font.SourceSansBold
searchBtn.TextSize = 14
searchBtn.TextColor3 = palette.text
searchBtn.Text = "Find"
searchBtn.Parent = bar

local summaryLabel = Instance.new("TextLabel")
summaryLabel.Size = UDim2.new(1, 0, 0, 18)
summaryLabel.BackgroundTransparency = 1
summaryLabel.Font = Enum.Font.SourceSans
summaryLabel.TextSize = 13
summaryLabel.TextColor3 = palette.muted
summaryLabel.TextXAlignment = Enum.TextXAlignment.Left
summaryLabel.Text = "Enter a query and press Find"
summaryLabel.LayoutOrder = 2
summaryLabel.Parent = root

local resultsScroll = Instance.new("ScrollingFrame")
resultsScroll.Size = UDim2.new(1, 0, 1, -58)
resultsScroll.BackgroundColor3 = palette.panel
resultsScroll.BorderColor3 = palette.border
resultsScroll.BorderSizePixel = 1
resultsScroll.ScrollBarThickness = 6
resultsScroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
resultsScroll.CanvasSize = UDim2.new(0, 0, 0, 0)
resultsScroll.LayoutOrder = 3
resultsScroll.Parent = root

local resultsList = Instance.new("UIListLayout")
resultsList.Padding = UDim.new(0, 3)
resultsList.SortOrder = Enum.SortOrder.LayoutOrder
resultsList.Parent = resultsScroll

local MAX_SHOWN_MATCHES = 300

local function jumpToMatch(scriptObj: LuaSourceContainer, lineNumber: number)
	Selection:Set({ scriptObj })
	pcall(function()
		plugin:OpenScript(scriptObj, lineNumber)
	end)
end

local function runSearch()
	for _, child in ipairs(resultsScroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local rawQuery = queryBox.Text
	if rawQuery == "" then
		summaryLabel.Text = "Enter a query and press Find"
		return
	end

	local needle = if matchCase then rawQuery else string.lower(rawQuery)
	local totalMatches = 0
	local matchedScripts = 0
	local shownRows = 0
	local order = 0

	for _, inst in ipairs(game:GetDescendants()) do
		if inst:IsA("LuaSourceContainer") then
			local okSrc, source = pcall(function()
				return (inst :: any).Source
			end)
			if okSrc and type(source) == "string" and source ~= "" then
				local scriptMatches = {}
				local lineNum = 0
				for line in string.gmatch(source .. "\n", "(.-)\n") do
					lineNum += 1
					local hay = if matchCase then line else string.lower(line)
					local okFind, found = pcall(string.find, hay, needle, 1, not usePattern)
					if okFind and found ~= nil then
						table.insert(scriptMatches, {
							line = lineNum,
							preview = string.gsub(line, "^%s+", ""),
						})
					end
				end

				if #scriptMatches > 0 then
					matchedScripts += 1
					totalMatches += #scriptMatches

					if shownRows < MAX_SHOWN_MATCHES then
						order += 1
						local headerBtn = Instance.new("TextButton")
						headerBtn.Size = UDim2.new(1, -8, 0, 24)
						headerBtn.BackgroundColor3 = palette.bg
						headerBtn.BorderSizePixel = 0
						headerBtn.Font = Enum.Font.SourceSansBold
						headerBtn.TextSize = 13
						headerBtn.TextColor3 = palette.text
						headerBtn.TextXAlignment = Enum.TextXAlignment.Left
						headerBtn.TextTruncate = Enum.TextTruncate.AtEnd
						headerBtn.Text = string.format(" %s (%d)", inst:GetFullName(), #scriptMatches)
						headerBtn.LayoutOrder = order
						headerBtn.Parent = resultsScroll
						headerBtn.MouseButton1Click:Connect(function()
							jumpToMatch(inst, scriptMatches[1].line)
						end)

						for _, m in ipairs(scriptMatches) do
							if shownRows >= MAX_SHOWN_MATCHES then
								break
							end
							shownRows += 1
							order += 1
							local rowBtn = Instance.new("TextButton")
							rowBtn.Size = UDim2.new(1, -18, 0, 20)
							rowBtn.BackgroundTransparency = 1
							rowBtn.Font = Enum.Font.Code
							rowBtn.TextSize = 12
							rowBtn.TextColor3 = palette.muted
							rowBtn.TextXAlignment = Enum.TextXAlignment.Left
							rowBtn.TextTruncate = Enum.TextTruncate.AtEnd
							rowBtn.Text = string.format("   L%d: %s", m.line, m.preview)
							rowBtn.LayoutOrder = order
							rowBtn.Parent = resultsScroll
							rowBtn.MouseButton1Click:Connect(function()
								jumpToMatch(inst, m.line)
							end)
						end
					end
				end
			end
		end
	end

	local suffix = if totalMatches > MAX_SHOWN_MATCHES
		then string.format(" (showing first %d)", MAX_SHOWN_MATCHES)
		else ""
	summaryLabel.Text = string.format("%d match(es) in %d script(s)%s", totalMatches, matchedScripts, suffix)
end

caseBtn.MouseButton1Click:Connect(function()
	matchCase = not matchCase
	caseBtn.BackgroundColor3 = if matchCase then palette.accent else palette.button
	if queryBox.Text ~= "" then
		runSearch()
	end
end)

patternBtn.MouseButton1Click:Connect(function()
	usePattern = not usePattern
	patternBtn.BackgroundColor3 = if usePattern then palette.accent else palette.button
	if queryBox.Text ~= "" then
		runSearch()
	end
end)

searchBtn.MouseButton1Click:Connect(runSearch)
queryBox.FocusLost:Connect(function(enterPressed)
	if enterPressed then
		runSearch()
	end
end)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
