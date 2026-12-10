-- Built-in Studio Plugin: Localization Tools
-- Inspects LocalizationTable entries, adds/updates keys, and exports CSV text.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local LocalizationService = game:GetService("LocalizationService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Localization"
local WIDGET_ID = "CleanRoom_LocalizationTools"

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
		warn("[LocalizationTools]", err)
	end
end

local function csvEscape(value: string): string
	if string.find(value, '[,"\n\r]') then
		return '"' .. string.gsub(value, '"', '""') .. '"'
	end
	return value
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"LocalizationToolsToggle",
	"Inspect LocalizationTable entries, add keys, and export CSV",
	"",
	"Localization"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	400,
	460,
	300,
	340
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Localization Tools"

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

local tableLabel = Instance.new("TextLabel")
tableLabel.Size = UDim2.new(1, 0, 0, 20)
tableLabel.BackgroundTransparency = 1
tableLabel.Font = Enum.Font.SourceSansBold
tableLabel.TextSize = 14
tableLabel.TextColor3 = palette.text
tableLabel.TextXAlignment = Enum.TextXAlignment.Left
tableLabel.Text = "Table: (none)"
tableLabel.LayoutOrder = 1
tableLabel.Parent = root

local function makeInput(placeholder: string, order: number, initial: string?): TextBox
	local box = Instance.new("TextBox")
	box.Size = UDim2.new(1, 0, 0, 24)
	box.BackgroundColor3 = palette.input
	box.BorderColor3 = palette.border
	box.BorderSizePixel = 1
	box.ClearTextOnFocus = false
	box.Font = Enum.Font.SourceSans
	box.TextSize = 13
	box.TextColor3 = palette.text
	box.PlaceholderColor3 = palette.muted
	box.PlaceholderText = placeholder
	box.Text = initial or ""
	box.TextXAlignment = Enum.TextXAlignment.Left
	box.LayoutOrder = order
	box.Parent = root
	return box
end

local keyBox = makeInput("Key (e.g. UI_PLAY_BUTTON)", 2)
local sourceBox = makeInput("Source text (e.g. Play)", 3)
local localeBox = makeInput("Locale code (e.g. es-es)", 4, "es-es")
local valueBox = makeInput("Translated text (e.g. Jugar)", 5)

local btnRow = Instance.new("Frame")
btnRow.Size = UDim2.new(1, 0, 0, 26)
btnRow.BackgroundTransparency = 1
btnRow.LayoutOrder = 6
btnRow.Parent = root

local btnLayout = Instance.new("UIListLayout")
btnLayout.FillDirection = Enum.FillDirection.Horizontal
btnLayout.Padding = UDim.new(0, 4)
btnLayout.SortOrder = Enum.SortOrder.LayoutOrder
btnLayout.Parent = btnRow

local function makeBtn(text: string, widthScale: number, primary: boolean, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(widthScale, -3, 1, 0)
	btn.BackgroundColor3 = if primary then palette.accent else palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 13
	btn.TextColor3 = palette.text
	btn.Text = text
	btn.LayoutOrder = order
	btn.Parent = btnRow
	return btn
end

local addKeyBtn = makeBtn("Add / Update", 0.34, true, 1)
local exportBtn = makeBtn("Export CSV", 0.33, false, 2)
local refreshBtn = makeBtn("Refresh", 0.33, false, 3)

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -245)
scroll.BackgroundColor3 = palette.panel
scroll.BorderColor3 = palette.border
scroll.BorderSizePixel = 1
scroll.ScrollBarThickness = 6
scroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
scroll.CanvasSize = UDim2.new(0, 0, 0, 0)
scroll.LayoutOrder = 7
scroll.Parent = root

local scrollList = Instance.new("UIListLayout")
scrollList.Padding = UDim.new(0, 3)
scrollList.SortOrder = Enum.SortOrder.LayoutOrder
scrollList.Parent = scroll

local csvOutput = Instance.new("TextBox")
csvOutput.Size = UDim2.new(1, 0, 0, 74)
csvOutput.BackgroundColor3 = palette.input
csvOutput.BorderColor3 = palette.border
csvOutput.BorderSizePixel = 1
csvOutput.ClearTextOnFocus = false
csvOutput.MultiLine = true
csvOutput.TextWrapped = false
csvOutput.Font = Enum.Font.Code
csvOutput.TextSize = 11
csvOutput.TextColor3 = palette.muted
csvOutput.PlaceholderText = "Exported CSV will appear here..."
csvOutput.Text = ""
csvOutput.TextXAlignment = Enum.TextXAlignment.Left
csvOutput.TextYAlignment = Enum.TextYAlignment.Top
csvOutput.LayoutOrder = 8
csvOutput.Parent = root

local function findTargetTable(): LocalizationTable?
	for _, inst in ipairs(Selection:Get()) do
		if inst:IsA("LocalizationTable") then
			return inst
		end
	end
	for _, inst in ipairs(LocalizationService:GetDescendants()) do
		if inst:IsA("LocalizationTable") then
			return inst
		end
	end
	for _, inst in ipairs(game:GetDescendants()) do
		if inst:IsA("LocalizationTable") then
			return inst
		end
	end
	return nil
end

local function ensureTable(): LocalizationTable
	local existing = findTargetTable()
	if existing then
		return existing
	end
	local created = Instance.new("LocalizationTable")
	created.Name = "LocalizationTable"
	created.SourceLocaleId = "en-us"
	created.Parent = LocalizationService
	return created
end

local function refreshEntries()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local tbl = findTargetTable()
	if not tbl then
		tableLabel.Text = "Table: (none — click Add / Update to create one)"
		return
	end

	local entries = tbl:GetEntries()
	tableLabel.Text = string.format("Table: %s (%d entries)", tbl:GetFullName(), #entries)

	for idx, entry in ipairs(entries) do
		local locales = {}
		if type(entry.Values) == "table" then
			for loc, val in pairs(entry.Values) do
				table.insert(locales, string.format("%s=%s", tostring(loc), tostring(val)))
			end
			table.sort(locales)
		end

		local row = Instance.new("TextButton")
		row.Size = UDim2.new(1, -8, 0, 34)
		row.BackgroundColor3 = palette.bg
		row.BorderSizePixel = 0
		row.Font = Enum.Font.SourceSans
		row.TextSize = 12
		row.TextColor3 = palette.text
		row.TextXAlignment = Enum.TextXAlignment.Left
		row.TextTruncate = Enum.TextTruncate.AtEnd
		row.Text = string.format(
			" [%s] %s | %s",
			tostring(entry.Key or ""),
			tostring(entry.Source or ""),
			table.concat(locales, "; ")
		)
		row.LayoutOrder = idx
		row.Parent = scroll
		row.MouseButton1Click:Connect(function()
			keyBox.Text = tostring(entry.Key or "")
			sourceBox.Text = tostring(entry.Source or "")
			if type(entry.Values) == "table" and entry.Values[localeBox.Text] then
				valueBox.Text = tostring(entry.Values[localeBox.Text])
			end
		end)
	end
end

addKeyBtn.MouseButton1Click:Connect(function()
	local key = string.gsub(keyBox.Text, "^%s*(.-)%s*$", "%1")
	local src = sourceBox.Text
	local loc = string.gsub(localeBox.Text, "^%s*(.-)%s*$", "%1")
	local val = valueBox.Text
	if key == "" and src == "" then
		csvOutput.Text = "Provide at least a Key or Source text."
		return
	end

	recordHistory("Update LocalizationTable Entry", function()
		local tbl = ensureTable()
		local entries = tbl:GetEntries()
		local updated = false
		for _, entry in ipairs(entries) do
			if (key ~= "" and entry.Key == key) or (key == "" and entry.Source == src) then
				entry.Source = if src ~= "" then src else entry.Source
				entry.Values = entry.Values or {}
				if loc ~= "" and val ~= "" then
					entry.Values[loc] = val
				end
				updated = true
				break
			end
		end
		if not updated then
			local values = {}
			if loc ~= "" and val ~= "" then
				values[loc] = val
			end
			table.insert(entries, {
				Key = key,
				Context = "",
				Example = "",
				Source = src,
				Values = values,
			})
		end
		tbl:SetEntries(entries)
	end)

	refreshEntries()
end)

exportBtn.MouseButton1Click:Connect(function()
	local tbl = findTargetTable()
	if not tbl then
		csvOutput.Text = "No LocalizationTable found."
		return
	end

	local entries = tbl:GetEntries()
	local localeSet = {}
	local locales = {}
	for _, entry in ipairs(entries) do
		if type(entry.Values) == "table" then
			for loc in pairs(entry.Values) do
				if not localeSet[loc] then
					localeSet[loc] = true
					table.insert(locales, loc)
				end
			end
		end
	end
	table.sort(locales)

	local header = { "Key", "Context", "Example", "Source" }
	for _, loc in ipairs(locales) do
		table.insert(header, loc)
	end

	local lines = { table.concat(header, ",") }
	for _, entry in ipairs(entries) do
		local cols = {
			csvEscape(tostring(entry.Key or "")),
			csvEscape(tostring(entry.Context or "")),
			csvEscape(tostring(entry.Example or "")),
			csvEscape(tostring(entry.Source or "")),
		}
		for _, loc in ipairs(locales) do
			local v = if type(entry.Values) == "table" then entry.Values[loc] else ""
			table.insert(cols, csvEscape(tostring(v or "")))
		end
		table.insert(lines, table.concat(cols, ","))
	end

	csvOutput.Text = table.concat(lines, "\n")
end)

refreshBtn.MouseButton1Click:Connect(refreshEntries)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshEntries()
	end
end))
table.insert(connections, Selection.SelectionChanged:Connect(function()
	if widget.Enabled then
		refreshEntries()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
