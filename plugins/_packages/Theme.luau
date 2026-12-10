-- Shared clean-room Studio theme and lightweight UI/history helper.
-- Uses only standard Roblox Studio APIs with safe fallbacks for headless/custom hosts.

local ChangeHistoryService = game:GetService("ChangeHistoryService")

local Theme = {}

export type Palette = {
	Background: Color3,
	Panel: Color3,
	Input: Color3,
	Border: Color3,
	Text: Color3,
	MutedText: Color3,
	Accent: Color3,
	AccentText: Color3,
	Button: Color3,
	ButtonHover: Color3,
	Danger: Color3,
	Success: Color3,
}

local DEFAULT_DARK: Palette = {
	Background = Color3.fromRGB(37, 37, 38),
	Panel = Color3.fromRGB(46, 46, 48),
	Input = Color3.fromRGB(30, 30, 32),
	Border = Color3.fromRGB(68, 68, 72),
	Text = Color3.fromRGB(235, 235, 238),
	MutedText = Color3.fromRGB(165, 165, 172),
	Accent = Color3.fromRGB(0, 122, 204),
	AccentText = Color3.fromRGB(255, 255, 255),
	Button = Color3.fromRGB(60, 60, 64),
	ButtonHover = Color3.fromRGB(76, 76, 82),
	Danger = Color3.fromRGB(196, 62, 62),
	Success = Color3.fromRGB(54, 152, 86),
}

local function tryStudioColor(guideColor: Enum.StudioStyleGuideColor, modifier: Enum.StudioStyleGuideModifier?, fallback: Color3): Color3
	local ok, color = pcall(function()
		local studio = settings().Studio
		if modifier then
			return studio.Theme:GetColor(guideColor, modifier)
		end
		return studio.Theme:GetColor(guideColor)
	end)
	if ok and typeof(color) == "Color3" then
		return color
	end
	return fallback
end

function Theme.getPalette(): Palette
	return {
		Background = tryStudioColor(Enum.StudioStyleGuideColor.MainBackground, nil, DEFAULT_DARK.Background),
		Panel = tryStudioColor(Enum.StudioStyleGuideColor.Titlebar, nil, DEFAULT_DARK.Panel),
		Input = tryStudioColor(Enum.StudioStyleGuideColor.InputFieldBackground, nil, DEFAULT_DARK.Input),
		Border = tryStudioColor(Enum.StudioStyleGuideColor.Border, nil, DEFAULT_DARK.Border),
		Text = tryStudioColor(Enum.StudioStyleGuideColor.MainText, nil, DEFAULT_DARK.Text),
		MutedText = tryStudioColor(Enum.StudioStyleGuideColor.DimmedText, nil, DEFAULT_DARK.MutedText),
		Accent = tryStudioColor(Enum.StudioStyleGuideColor.MainButton, nil, DEFAULT_DARK.Accent),
		AccentText = tryStudioColor(Enum.StudioStyleGuideColor.BrightText, nil, DEFAULT_DARK.AccentText),
		Button = tryStudioColor(Enum.StudioStyleGuideColor.Button, nil, DEFAULT_DARK.Button),
		ButtonHover = tryStudioColor(Enum.StudioStyleGuideColor.Button, Enum.StudioStyleGuideModifier.Hover, DEFAULT_DARK.ButtonHover),
		Danger = DEFAULT_DARK.Danger,
		Success = DEFAULT_DARK.Success,
	}
end

function Theme.onThemeChanged(callback: (Palette) -> ()): RBXScriptConnection?
	local ok, conn = pcall(function()
		return settings().Studio.ThemeChanged:Connect(function()
			callback(Theme.getPalette())
		end)
	end)
	if ok then
		return conn
	end
	return nil
end

function Theme.addCorner(parent: GuiObject, radius: number?): UICorner
	local corner = Instance.new("UICorner")
	corner.CornerRadius = UDim.new(0, radius or 4)
	corner.Parent = parent
	return corner
end

function Theme.addPadding(parent: GuiObject, px: number?): UIPadding
	local pad = Instance.new("UIPadding")
	local u = UDim.new(0, px or 8)
	pad.PaddingTop = u
	pad.PaddingBottom = u
	pad.PaddingLeft = u
	pad.PaddingRight = u
	pad.Parent = parent
	return pad
end

function Theme.addListLayout(parent: GuiObject, paddingPx: number?, direction: Enum.FillDirection?): UIListLayout
	local layout = Instance.new("UIListLayout")
	layout.Padding = UDim.new(0, paddingPx or 6)
	layout.FillDirection = direction or Enum.FillDirection.Vertical
	layout.SortOrder = Enum.SortOrder.LayoutOrder
	layout.Parent = parent
	return layout
end

function Theme.createRoot(widget: DockWidgetPluginGui, palette: Palette?): Frame
	local p = palette or Theme.getPalette()
	local root = Instance.new("Frame")
	root.Name = "Root"
	root.Size = UDim2.fromScale(1, 1)
	root.BackgroundColor3 = p.Background
	root.BorderSizePixel = 0
	root.Parent = widget
	Theme.addPadding(root, 8)
	return root
end

function Theme.createLabel(parent: Instance, text: string, palette: Palette?, opts: { muted: boolean?, bold: boolean?, height: number?, order: number? }?): TextLabel
	local p = palette or Theme.getPalette()
	local o = opts or {}
	local label = Instance.new("TextLabel")
	label.BackgroundTransparency = 1
	label.Size = UDim2.new(1, 0, 0, o.height or 20)
	label.Font = if o.bold then Enum.Font.SourceSansBold else Enum.Font.SourceSans
	label.TextSize = if o.bold then 15 else 14
	label.TextColor3 = if o.muted then p.MutedText else p.Text
	label.TextXAlignment = Enum.TextXAlignment.Left
	label.TextTruncate = Enum.TextTruncate.AtEnd
	label.Text = text
	label.LayoutOrder = o.order or 0
	label.Parent = parent
	return label
end

function Theme.createButton(parent: Instance, text: string, palette: Palette?, opts: { primary: boolean?, danger: boolean?, size: UDim2?, order: number? }?): TextButton
	local p = palette or Theme.getPalette()
	local o = opts or {}
	local btn = Instance.new("TextButton")
	btn.Size = o.size or UDim2.new(1, 0, 0, 26)
	btn.BackgroundColor3 = if o.danger then p.Danger elseif o.primary then p.Accent else p.Button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 14
	btn.TextColor3 = if o.primary or o.danger then p.AccentText else p.Text
	btn.Text = text
	btn.AutoButtonColor = true
	btn.LayoutOrder = o.order or 0
	btn.Parent = parent
	Theme.addCorner(btn, 4)
	return btn
end

function Theme.createTextBox(parent: Instance, placeholder: string, initialText: string?, palette: Palette?, opts: { size: UDim2?, order: number? }?): TextBox
	local p = palette or Theme.getPalette()
	local o = opts or {}
	local box = Instance.new("TextBox")
	box.Size = o.size or UDim2.new(1, 0, 0, 26)
	box.BackgroundColor3 = p.Input
	box.BorderColor3 = p.Border
	box.BorderSizePixel = 1
	box.ClearTextOnFocus = false
	box.Font = Enum.Font.SourceSans
	box.TextSize = 14
	box.TextColor3 = p.Text
	box.PlaceholderColor3 = p.MutedText
	box.PlaceholderText = placeholder
	box.Text = initialText or ""
	box.TextXAlignment = Enum.TextXAlignment.Left
	box.LayoutOrder = o.order or 0
	box.Parent = parent
	Theme.addCorner(box, 4)
	Theme.addPadding(box, 4)
	return box
end

function Theme.createScrollFrame(parent: Instance, size: UDim2, palette: Palette?, order: number?): ScrollingFrame
	local p = palette or Theme.getPalette()
	local scroll = Instance.new("ScrollingFrame")
	scroll.Size = size
	scroll.BackgroundColor3 = p.Panel
	scroll.BorderColor3 = p.Border
	scroll.BorderSizePixel = 1
	scroll.ScrollBarThickness = 6
	scroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
	scroll.CanvasSize = UDim2.new(0, 0, 0, 0)
	scroll.LayoutOrder = order or 0
	scroll.Parent = parent
	Theme.addCorner(scroll, 4)
	Theme.addPadding(scroll, 6)
	Theme.addListLayout(scroll, 4)
	return scroll
end

function Theme.recordAction(actionName: string, displayName: string, callback: () -> ()): boolean
	local recording: string? = nil
	local okBegin, rec = pcall(function()
		return ChangeHistoryService:TryBeginRecording(actionName, displayName)
	end)
	if okBegin and type(rec) == "string" then
		recording = rec
	end

	local okRun, err = pcall(callback)
	if recording then
		pcall(function()
			local op = if okRun
				then Enum.FinishRecordingOperation.Commit
				else Enum.FinishRecordingOperation.Cancel
			ChangeHistoryService:FinishRecording(recording, op)
		end)
	elseif okRun then
		pcall(function()
			ChangeHistoryService:SetWaypoint(actionName)
		end)
	end

	if not okRun then
		warn(string.format("[%s] %s", actionName, tostring(err)))
	end
	return okRun
end

return Theme
