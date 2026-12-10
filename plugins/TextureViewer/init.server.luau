-- Built-in Studio Plugin: Texture Viewer
-- Lists all Decal, Texture, ImageLabel, ImageButton, MeshPart, and SurfaceAppearance texture asset IDs in the place.

local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "View"
local WIDGET_ID = "CleanRoom_TextureViewer"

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
	"TextureViewerToggle",
	"Inspect all texture asset IDs used across the place",
	"",
	"Texture Viewer"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	400,
	450,
	300,
	320
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Texture Viewer"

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

local topBar = Instance.new("Frame")
topBar.Size = UDim2.new(1, 0, 0, 26)
topBar.BackgroundTransparency = 1
topBar.LayoutOrder = 1
topBar.Parent = root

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
filterBox.PlaceholderText = "Filter by asset ID or class..."
filterBox.Text = ""
filterBox.TextXAlignment = Enum.TextXAlignment.Left
filterBox.Parent = topBar

local refreshBtn = Instance.new("TextButton")
refreshBtn.Size = UDim2.new(0, 70, 1, 0)
refreshBtn.Position = UDim2.new(1, -70, 0, 0)
refreshBtn.BackgroundColor3 = palette.button
refreshBtn.BorderSizePixel = 0
refreshBtn.Font = Enum.Font.SourceSansSemibold
refreshBtn.TextSize = 13
refreshBtn.TextColor3 = palette.text
refreshBtn.Text = "Scan"
refreshBtn.Parent = topBar

local previewBox = Instance.new("Frame")
previewBox.Size = UDim2.new(1, 0, 0, 96)
previewBox.BackgroundColor3 = palette.panel
previewBox.BorderColor3 = palette.border
previewBox.BorderSizePixel = 1
previewBox.LayoutOrder = 2
previewBox.Parent = root

local previewImage = Instance.new("ImageLabel")
previewImage.Size = UDim2.fromOffset(84, 84)
previewImage.Position = UDim2.fromOffset(6, 6)
previewImage.BackgroundColor3 = palette.input
previewImage.BorderSizePixel = 0
previewImage.ScaleType = Enum.ScaleType.Fit
previewImage.Image = ""
previewImage.Parent = previewBox

local previewInfo = Instance.new("TextLabel")
previewInfo.Size = UDim2.new(1, -102, 1, -12)
previewInfo.Position = UDim2.fromOffset(96, 6)
previewInfo.BackgroundTransparency = 1
previewInfo.Font = Enum.Font.Code
previewInfo.TextSize = 12
previewInfo.TextColor3 = palette.text
previewInfo.TextWrapped = true
previewInfo.TextXAlignment = Enum.TextXAlignment.Left
previewInfo.TextYAlignment = Enum.TextYAlignment.Top
previewInfo.Text = "Select a texture below to preview"
previewInfo.Parent = previewBox

local summaryLabel = Instance.new("TextLabel")
summaryLabel.Size = UDim2.new(1, 0, 0, 18)
summaryLabel.BackgroundTransparency = 1
summaryLabel.Font = Enum.Font.SourceSans
summaryLabel.TextSize = 12
summaryLabel.TextColor3 = palette.muted
summaryLabel.TextXAlignment = Enum.TextXAlignment.Left
summaryLabel.Text = "0 unique textures found"
summaryLabel.LayoutOrder = 3
summaryLabel.Parent = root

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -162)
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

type TextureBucket = {
	assetId: string,
	instances: { Instance },
	sources: { [string]: boolean },
}

local function recordTexture(buckets: { [string]: TextureBucket }, assetId: string?, inst: Instance, label: string)
	if type(assetId) ~= "string" or assetId == "" then
		return
	end
	local bucket = buckets[assetId]
	if not bucket then
		bucket = { assetId = assetId, instances = {}, sources = {} }
		buckets[assetId] = bucket
	end
	bucket.sources[label] = true
	table.insert(bucket.instances, inst)
end

local function scanTextures(): { TextureBucket }
	local buckets: { [string]: TextureBucket } = {}
	for _, inst in ipairs(game:GetDescendants()) do
		if inst:IsA("Decal") or inst:IsA("Texture") then
			recordTexture(buckets, inst.Texture, inst, inst.ClassName)
		elseif inst:IsA("ImageLabel") or inst:IsA("ImageButton") then
			recordTexture(buckets, inst.Image, inst, inst.ClassName)
		elseif inst:IsA("MeshPart") then
			recordTexture(buckets, inst.TextureID, inst, "MeshPart")
		elseif inst:IsA("SurfaceAppearance") then
			recordTexture(buckets, inst.ColorMap, inst, "SurfaceAppearance.ColorMap")
			recordTexture(buckets, inst.MetalnessMap, inst, "SurfaceAppearance.MetalnessMap")
			recordTexture(buckets, inst.NormalMap, inst, "SurfaceAppearance.NormalMap")
			recordTexture(buckets, inst.RoughnessMap, inst, "SurfaceAppearance.RoughnessMap")
		end
	end

	local listOut = {}
	for _, bucket in pairs(buckets) do
		table.insert(listOut, bucket)
	end
	table.sort(listOut, function(a, b)
		if #a.instances ~= #b.instances then
			return #a.instances > #b.instances
		end
		return a.assetId < b.assetId
	end)
	return listOut
end

local function refresh()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local buckets = scanTextures()
	local query = string.lower(filterBox.Text)
	local shown = 0

	for _, bucket in ipairs(buckets) do
		local sourceNames = {}
		for k in pairs(bucket.sources) do
			table.insert(sourceNames, k)
		end
		table.sort(sourceNames)
		local sourceStr = table.concat(sourceNames, ", ")
		local hay = string.lower(bucket.assetId .. " " .. sourceStr)

		if query == "" or string.find(hay, query, 1, true) then
			shown += 1
			local row = Instance.new("Frame")
			row.Size = UDim2.new(1, -8, 0, 34)
			row.BackgroundColor3 = palette.bg
			row.BorderSizePixel = 0
			row.LayoutOrder = shown
			row.Parent = scroll

			local btn = Instance.new("TextButton")
			btn.Size = UDim2.new(1, -64, 1, 0)
			btn.Position = UDim2.fromOffset(4, 0)
			btn.BackgroundTransparency = 1
			btn.Font = Enum.Font.Code
			btn.TextSize = 11
			btn.TextColor3 = palette.text
			btn.TextXAlignment = Enum.TextXAlignment.Left
			btn.TextTruncate = Enum.TextTruncate.AtEnd
			btn.Text = string.format("(%dx) %s", #bucket.instances, bucket.assetId)
			btn.Parent = row
			btn.MouseButton1Click:Connect(function()
				previewImage.Image = bucket.assetId
				previewInfo.Text = string.format(
					"Asset: %s\nUses: %d\nTypes: %s",
					bucket.assetId,
					#bucket.instances,
					sourceStr
				)
			end)

			local selBtn = Instance.new("TextButton")
			selBtn.Size = UDim2.new(0, 56, 0, 22)
			selBtn.Position = UDim2.new(1, -58, 0, 6)
			selBtn.BackgroundColor3 = palette.button
			selBtn.BorderSizePixel = 0
			selBtn.Font = Enum.Font.SourceSans
			selBtn.TextSize = 11
			selBtn.TextColor3 = palette.text
			selBtn.Text = "Select"
			selBtn.Parent = row
			selBtn.MouseButton1Click:Connect(function()
				Selection:Set(bucket.instances)
			end)
		end
	end

	summaryLabel.Text = string.format("%d unique texture(s) shown", shown)
end

refreshBtn.MouseButton1Click:Connect(refresh)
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

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
