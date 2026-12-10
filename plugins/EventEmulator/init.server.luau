-- Built-in Studio Plugin: Event Emulator
-- Inspects and triggers RemoteEvent / BindableEvent instances with custom arguments for testing.

local HttpService = game:GetService("HttpService")
local RunService = game:GetService("RunService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Test"
local WIDGET_ID = "CleanRoom_EventEmulator"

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
	"EventEmulatorToggle",
	"Inspect and trigger RemoteEvent and BindableEvent instances",
	"",
	"Event Emulator"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	380,
	430,
	280,
	300
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Event Emulator"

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

local searchRow = Instance.new("Frame")
searchRow.Size = UDim2.new(1, 0, 0, 26)
searchRow.BackgroundTransparency = 1
searchRow.LayoutOrder = 1
searchRow.Parent = root

local searchBox = Instance.new("TextBox")
searchBox.Size = UDim2.new(1, -74, 1, 0)
searchBox.BackgroundColor3 = palette.input
searchBox.BorderColor3 = palette.border
searchBox.BorderSizePixel = 1
searchBox.ClearTextOnFocus = false
searchBox.Font = Enum.Font.SourceSans
searchBox.TextSize = 14
searchBox.TextColor3 = palette.text
searchBox.PlaceholderColor3 = palette.muted
searchBox.PlaceholderText = "Filter RemoteEvent / BindableEvent..."
searchBox.Text = ""
searchBox.TextXAlignment = Enum.TextXAlignment.Left
searchBox.Parent = searchRow

local refreshBtn = Instance.new("TextButton")
refreshBtn.Size = UDim2.new(0, 70, 1, 0)
refreshBtn.Position = UDim2.new(1, -70, 0, 0)
refreshBtn.BackgroundColor3 = palette.button
refreshBtn.BorderSizePixel = 0
refreshBtn.Font = Enum.Font.SourceSansSemibold
refreshBtn.TextSize = 13
refreshBtn.TextColor3 = palette.text
refreshBtn.Text = "Refresh"
refreshBtn.Parent = searchRow

local eventScroll = Instance.new("ScrollingFrame")
eventScroll.Size = UDim2.new(1, 0, 0, 190)
eventScroll.BackgroundColor3 = palette.panel
eventScroll.BorderColor3 = palette.border
eventScroll.BorderSizePixel = 1
eventScroll.ScrollBarThickness = 6
eventScroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
eventScroll.CanvasSize = UDim2.new(0, 0, 0, 0)
eventScroll.LayoutOrder = 2
eventScroll.Parent = root

local eventList = Instance.new("UIListLayout")
eventList.Padding = UDim.new(0, 3)
eventList.SortOrder = Enum.SortOrder.LayoutOrder
eventList.Parent = eventScroll

local selectedLabel = Instance.new("TextLabel")
selectedLabel.Size = UDim2.new(1, 0, 0, 20)
selectedLabel.BackgroundTransparency = 1
selectedLabel.Font = Enum.Font.SourceSansBold
selectedLabel.TextSize = 13
selectedLabel.TextColor3 = palette.text
selectedLabel.TextXAlignment = Enum.TextXAlignment.Left
selectedLabel.TextTruncate = Enum.TextTruncate.AtEnd
selectedLabel.Text = "Selected: (none)"
selectedLabel.LayoutOrder = 3
selectedLabel.Parent = root

local argsBox = Instance.new("TextBox")
argsBox.Size = UDim2.new(1, 0, 0, 52)
argsBox.BackgroundColor3 = palette.input
argsBox.BorderColor3 = palette.border
argsBox.BorderSizePixel = 1
argsBox.ClearTextOnFocus = false
argsBox.MultiLine = true
argsBox.TextWrapped = true
argsBox.Font = Enum.Font.Code
argsBox.TextSize = 13
argsBox.TextColor3 = palette.text
argsBox.PlaceholderColor3 = palette.muted
argsBox.PlaceholderText = 'JSON array of args, e.g. ["hello", 42, true] or comma-separated values'
argsBox.Text = ""
argsBox.TextXAlignment = Enum.TextXAlignment.Left
argsBox.TextYAlignment = Enum.TextYAlignment.Top
argsBox.LayoutOrder = 4
argsBox.Parent = root

local actionRow = Instance.new("Frame")
actionRow.Size = UDim2.new(1, 0, 0, 28)
actionRow.BackgroundTransparency = 1
actionRow.LayoutOrder = 5
actionRow.Parent = root

local fireBtn = Instance.new("TextButton")
fireBtn.Size = UDim2.new(0.65, -4, 1, 0)
fireBtn.BackgroundColor3 = palette.accent
fireBtn.BorderSizePixel = 0
fireBtn.Font = Enum.Font.SourceSansBold
fireBtn.TextSize = 14
fireBtn.TextColor3 = palette.text
fireBtn.Text = "Fire Event"
fireBtn.Parent = actionRow

local selectBtn = Instance.new("TextButton")
selectBtn.Size = UDim2.new(0.35, 0, 1, 0)
selectBtn.Position = UDim2.fromScale(0.65, 0)
selectBtn.BackgroundColor3 = palette.button
selectBtn.BorderSizePixel = 0
selectBtn.Font = Enum.Font.SourceSansSemibold
selectBtn.TextSize = 13
selectBtn.TextColor3 = palette.text
selectBtn.Text = "Select"
selectBtn.Parent = actionRow

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 1, -340)
statusLabel.BackgroundColor3 = palette.panel
statusLabel.BorderColor3 = palette.border
statusLabel.BorderSizePixel = 1
statusLabel.Font = Enum.Font.Code
statusLabel.TextSize = 12
statusLabel.TextColor3 = palette.muted
statusLabel.TextWrapped = true
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.TextYAlignment = Enum.TextYAlignment.Top
statusLabel.Text = "Ready."
statusLabel.LayoutOrder = 6
statusLabel.Parent = root

local currentEvent: Instance? = nil

local function parseArguments(raw: string): { any }
	local trimmed = string.gsub(raw, "^%s*(.-)%s*$", "%1")
	if trimmed == "" then
		return {}
	end
	if string.sub(trimmed, 1, 1) == "[" then
		local ok, decoded = pcall(function()
			return HttpService:JSONDecode(trimmed)
		end)
		if ok and type(decoded) == "table" then
			return decoded
		end
	end

	local args = {}
	for part in string.gmatch(trimmed, "[^,]+") do
		local token = string.gsub(part, "^%s*(.-)%s*$", "%1")
		if token == "true" then
			table.insert(args, true)
		elseif token == "false" then
			table.insert(args, false)
		elseif token == "nil" then
			table.insert(args, nil)
		elseif tonumber(token) ~= nil then
			table.insert(args, tonumber(token))
		else
			local unquoted = string.match(token, '^"(.*)"$') or string.match(token, "^'(.*)'$")
			table.insert(args, unquoted or token)
		end
	end
	return args
end

local function selectEvent(inst: Instance?)
	currentEvent = inst
	if inst then
		selectedLabel.Text = string.format("Selected: [%s] %s", inst.ClassName, inst:GetFullName())
	else
		selectedLabel.Text = "Selected: (none)"
	end
end

local function refreshEvents()
	for _, child in ipairs(eventScroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local query = string.lower(searchBox.Text)
	local count = 0
	for _, inst in ipairs(game:GetDescendants()) do
		if inst:IsA("RemoteEvent") or inst:IsA("BindableEvent") then
			local fullName = inst:GetFullName()
			if query == "" or string.find(string.lower(fullName), query, 1, true) then
				count += 1
				local btn = Instance.new("TextButton")
				btn.Size = UDim2.new(1, -8, 0, 26)
				btn.BackgroundColor3 = if inst == currentEvent then palette.accent else palette.bg
				btn.BorderSizePixel = 0
				btn.Font = Enum.Font.SourceSans
				btn.TextSize = 13
				btn.TextColor3 = palette.text
				btn.TextXAlignment = Enum.TextXAlignment.Left
				btn.TextTruncate = Enum.TextTruncate.AtEnd
				btn.Text = string.format(" [%s] %s", if inst:IsA("RemoteEvent") then "Remote" else "Bindable", fullName)
				btn.LayoutOrder = count
				btn.Parent = eventScroll
				btn.MouseButton1Click:Connect(function()
					selectEvent(inst)
					refreshEvents()
				end)
			end
		end
	end

	statusLabel.Text = string.format("Found %d event(s).", count)
end

fireBtn.MouseButton1Click:Connect(function()
	local target = currentEvent
	if not target or not target.Parent then
		statusLabel.Text = "No valid event selected."
		return
	end

	local args = parseArguments(argsBox.Text)
	local ok, err = pcall(function()
		if target:IsA("BindableEvent") then
			target:Fire(table.unpack(args))
		elseif target:IsA("RemoteEvent") then
			if RunService:IsClient() and not RunService:IsServer() then
				target:FireServer(table.unpack(args))
			else
				target:FireAllClients(table.unpack(args))
			end
		end
	end)

	if ok then
		statusLabel.Text = string.format("Fired %s (%s) with %d arg(s).", target.Name, target.ClassName, #args)
	else
		statusLabel.Text = string.format("Failed to fire %s: %s", target.Name, tostring(err))
	end
end)

selectBtn.MouseButton1Click:Connect(function()
	if currentEvent and currentEvent.Parent then
		Selection:Set({ currentEvent })
	end
end)

refreshBtn.MouseButton1Click:Connect(refreshEvents)
searchBox:GetPropertyChangedSignal("Text"):Connect(refreshEvents)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshEvents()
	end
end))
table.insert(connections, Selection.SelectionChanged:Connect(function()
	if not widget.Enabled then
		return
	end
	local sel = Selection:Get()
	if #sel == 1 and (sel[1]:IsA("RemoteEvent") or sel[1]:IsA("BindableEvent")) then
		selectEvent(sel[1])
		refreshEvents()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
