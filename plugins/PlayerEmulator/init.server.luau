-- Built-in Studio Plugin: Player Emulator
-- Configures local test locale, country/region, and policy simulation settings persisted in plugin settings.

local TOOLBAR_NAME = "Test"
local WIDGET_ID = "CleanRoom_PlayerEmulator"
local SETTING_KEY = "CleanRoom_PlayerEmulator_Config"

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

local DEFAULTS = {
	Enabled = false,
	LocaleId = "en-us",
	CountryRegionCode = "US",
	ArePaidRandomItemsRestricted = false,
	IsSubjectToChinaPolicies = false,
	AllowedExternalLinks = "Discord,YouTube,Twitch",
}

local PRESETS = {
	{ label = "US", locale = "en-us", country = "US", paidRestricted = false, china = false },
	{ label = "GB", locale = "en-gb", country = "GB", paidRestricted = false, china = false },
	{ label = "NL", locale = "nl-nl", country = "NL", paidRestricted = true, china = false },
	{ label = "JP", locale = "ja-jp", country = "JP", paidRestricted = false, china = false },
	{ label = "DE", locale = "de-de", country = "DE", paidRestricted = false, china = false },
	{ label = "IN", locale = "en-in", country = "IN", paidRestricted = false, china = false },
}

local function loadConfig()
	local cfg = table.clone(DEFAULTS)
	local ok, saved = pcall(function()
		return plugin:GetSetting(SETTING_KEY)
	end)
	if ok and type(saved) == "table" then
		for k, v in pairs(saved) do
			if cfg[k] ~= nil then
				cfg[k] = v
			end
		end
	end
	return cfg
end

local config = loadConfig()

local function saveConfig()
	pcall(function()
		plugin:SetSetting(SETTING_KEY, config)
	end)
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"PlayerEmulatorToggle",
	"Configure local test locale, country/region, and policy simulation settings",
	"",
	"Player Emulator"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	340,
	400,
	280,
	320
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Player Emulator"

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

local function makeToggleRow(labelText: string, order: number): TextButton
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 26)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = root

	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(1, -76, 1, 0)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSansSemibold
	lbl.TextSize = 13
	lbl.TextColor3 = palette.text
	lbl.TextXAlignment = Enum.TextXAlignment.Left
	lbl.Text = labelText
	lbl.Parent = row

	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(0, 70, 1, 0)
	btn.Position = UDim2.new(1, -70, 0, 0)
	btn.BackgroundColor3 = palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansBold
	btn.TextSize = 12
	btn.TextColor3 = palette.text
	btn.Text = "OFF"
	btn.Parent = row
	return btn
end

local function makeInputRow(labelText: string, placeholder: string, order: number): TextBox
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 26)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = root

	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(0.45, 0, 1, 0)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSans
	lbl.TextSize = 13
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
	box.TextSize = 13
	box.TextColor3 = palette.text
	box.PlaceholderColor3 = palette.muted
	box.PlaceholderText = placeholder
	box.Text = ""
	box.TextXAlignment = Enum.TextXAlignment.Left
	box.Parent = row
	return box
end

local enabledBtn = makeToggleRow("Enable Player Emulator", 1)
local localeBox = makeInputRow("Locale ID", "en-us", 2)
local countryBox = makeInputRow("Country / Region Code", "US", 3)
local paidRestrictedBtn = makeToggleRow("Paid Random Items Restricted", 4)
local chinaPolicyBtn = makeToggleRow("Subject To China Policies", 5)
local linksBox = makeInputRow("Allowed External Links", "Discord,YouTube", 6)

local presetLabel = Instance.new("TextLabel")
presetLabel.Size = UDim2.new(1, 0, 0, 18)
presetLabel.BackgroundTransparency = 1
presetLabel.Font = Enum.Font.SourceSansSemibold
presetLabel.TextSize = 13
presetLabel.TextColor3 = palette.muted
presetLabel.TextXAlignment = Enum.TextXAlignment.Left
presetLabel.Text = "Quick Region Presets"
presetLabel.LayoutOrder = 7
presetLabel.Parent = root

local presetRow = Instance.new("Frame")
presetRow.Size = UDim2.new(1, 0, 0, 26)
presetRow.BackgroundTransparency = 1
presetRow.LayoutOrder = 8
presetRow.Parent = root

local presetLayout = Instance.new("UIListLayout")
presetLayout.FillDirection = Enum.FillDirection.Horizontal
presetLayout.Padding = UDim.new(0, 4)
presetLayout.SortOrder = Enum.SortOrder.LayoutOrder
presetLayout.Parent = presetRow

local saveBtn = Instance.new("TextButton")
saveBtn.Size = UDim2.new(1, 0, 0, 28)
saveBtn.BackgroundColor3 = palette.accent
saveBtn.BorderSizePixel = 0
saveBtn.Font = Enum.Font.SourceSansBold
saveBtn.TextSize = 14
saveBtn.TextColor3 = palette.text
saveBtn.Text = "Save Settings"
saveBtn.LayoutOrder = 9
saveBtn.Parent = root

local resetBtn = Instance.new("TextButton")
resetBtn.Size = UDim2.new(1, 0, 0, 26)
resetBtn.BackgroundColor3 = palette.button
resetBtn.BorderSizePixel = 0
resetBtn.Font = Enum.Font.SourceSansSemibold
resetBtn.TextSize = 13
resetBtn.TextColor3 = palette.text
resetBtn.Text = "Reset to Defaults"
resetBtn.LayoutOrder = 10
resetBtn.Parent = root

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 20)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSans
statusLabel.TextSize = 12
statusLabel.TextColor3 = palette.muted
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Settings stored in plugin preferences."
statusLabel.LayoutOrder = 11
statusLabel.Parent = root

local function styleToggle(btn: TextButton, state: boolean)
	btn.Text = if state then "ON" else "OFF"
	btn.BackgroundColor3 = if state then palette.success else palette.button
end

local function syncUI()
	styleToggle(enabledBtn, config.Enabled)
	styleToggle(paidRestrictedBtn, config.ArePaidRandomItemsRestricted)
	styleToggle(chinaPolicyBtn, config.IsSubjectToChinaPolicies)
	localeBox.Text = tostring(config.LocaleId)
	countryBox.Text = tostring(config.CountryRegionCode)
	linksBox.Text = tostring(config.AllowedExternalLinks)
end

for idx, preset in ipairs(PRESETS) do
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(1 / #PRESETS, -4, 1, 0)
	btn.BackgroundColor3 = palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 12
	btn.TextColor3 = palette.text
	btn.Text = preset.label
	btn.LayoutOrder = idx
	btn.Parent = presetRow
	btn.MouseButton1Click:Connect(function()
		config.LocaleId = preset.locale
		config.CountryRegionCode = preset.country
		config.ArePaidRandomItemsRestricted = preset.paidRestricted
		config.IsSubjectToChinaPolicies = preset.china
		saveConfig()
		syncUI()
		statusLabel.Text = string.format("Applied preset: %s (%s)", preset.country, preset.locale)
	end)
end

enabledBtn.MouseButton1Click:Connect(function()
	config.Enabled = not config.Enabled
	saveConfig()
	syncUI()
end)

paidRestrictedBtn.MouseButton1Click:Connect(function()
	config.ArePaidRandomItemsRestricted = not config.ArePaidRandomItemsRestricted
	saveConfig()
	syncUI()
end)

chinaPolicyBtn.MouseButton1Click:Connect(function()
	config.IsSubjectToChinaPolicies = not config.IsSubjectToChinaPolicies
	saveConfig()
	syncUI()
end)

saveBtn.MouseButton1Click:Connect(function()
	config.LocaleId = string.gsub(localeBox.Text, "^%s*(.-)%s*$", "%1")
	config.CountryRegionCode = string.upper(string.gsub(countryBox.Text, "^%s*(.-)%s*$", "%1"))
	config.AllowedExternalLinks = linksBox.Text
	saveConfig()
	syncUI()
	statusLabel.Text = string.format("Saved (%s / %s)", config.CountryRegionCode, config.LocaleId)
end)

resetBtn.MouseButton1Click:Connect(function()
	config = table.clone(DEFAULTS)
	saveConfig()
	syncUI()
	statusLabel.Text = "Reset Player Emulator settings to defaults."
end)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		syncUI()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)

syncUI()
