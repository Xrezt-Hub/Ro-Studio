-- Built-in Studio Plugin: Material Manager
-- Browses Enum.Material and MaterialService MaterialVariant overrides, applies to selection, and creates variants.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local MaterialService = game:GetService("MaterialService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "Model"
local WIDGET_ID = "CleanRoom_MaterialManager"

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
		warn("[MaterialManager]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"MaterialManagerToggle",
	"Browse Enum.Material and MaterialVariant overrides and apply to selected parts",
	"",
	"Material Manager"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	360,
	440,
	280,
	320
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Material Manager"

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
searchBox.Size = UDim2.new(1, -138, 1, 0)
searchBox.BackgroundColor3 = palette.input
searchBox.BorderColor3 = palette.border
searchBox.BorderSizePixel = 1
searchBox.ClearTextOnFocus = false
searchBox.Font = Enum.Font.SourceSans
searchBox.TextSize = 14
searchBox.TextColor3 = palette.text
searchBox.PlaceholderColor3 = palette.muted
searchBox.PlaceholderText = "Search materials or variants..."
searchBox.Text = ""
searchBox.TextXAlignment = Enum.TextXAlignment.Left
searchBox.Parent = searchRow

local newVariantBtn = Instance.new("TextButton")
newVariantBtn.Size = UDim2.new(0, 82, 1, 0)
newVariantBtn.Position = UDim2.new(1, -134, 0, 0)
newVariantBtn.BackgroundColor3 = palette.accent
newVariantBtn.BorderSizePixel = 0
newVariantBtn.Font = Enum.Font.SourceSansSemibold
newVariantBtn.TextSize = 12
newVariantBtn.TextColor3 = palette.text
newVariantBtn.Text = "+ Variant"
newVariantBtn.Parent = searchRow

local refreshBtn = Instance.new("TextButton")
refreshBtn.Size = UDim2.new(0, 48, 1, 0)
refreshBtn.Position = UDim2.new(1, -48, 0, 0)
refreshBtn.BackgroundColor3 = palette.button
refreshBtn.BorderSizePixel = 0
refreshBtn.Font = Enum.Font.SourceSansSemibold
refreshBtn.TextSize = 12
refreshBtn.TextColor3 = palette.text
refreshBtn.Text = "Sync"
refreshBtn.Parent = searchRow

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 18)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSans
statusLabel.TextSize = 13
statusLabel.TextColor3 = palette.muted
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Click a material or variant to apply to selected BaseParts"
statusLabel.LayoutOrder = 2
statusLabel.Parent = root

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -56)
scroll.BackgroundColor3 = palette.panel
scroll.BorderColor3 = palette.border
scroll.BorderSizePixel = 1
scroll.ScrollBarThickness = 6
scroll.AutomaticCanvasSize = Enum.AutomaticSize.Y
scroll.CanvasSize = UDim2.new(0, 0, 0, 0)
scroll.LayoutOrder = 3
scroll.Parent = root

local scrollList = Instance.new("UIListLayout")
scrollList.Padding = UDim.new(0, 3)
scrollList.SortOrder = Enum.SortOrder.LayoutOrder
scrollList.Parent = scroll

local function collectSelectedParts(): { BasePart }
	local parts = {}
	local seen = {}
	for _, inst in ipairs(Selection:Get()) do
		if inst:IsA("BasePart") and not seen[inst] then
			seen[inst] = true
			table.insert(parts, inst)
		elseif inst:IsA("Model") then
			for _, desc in ipairs(inst:GetDescendants()) do
				if desc:IsA("BasePart") and not seen[desc] then
					seen[desc] = true
					table.insert(parts, desc)
				end
			end
		end
	end
	return parts
end

local function applyMaterial(material: Enum.Material, variantName: string)
	local parts = collectSelectedParts()
	if #parts == 0 then
		statusLabel.Text = "Select one or more BaseParts or Models first"
		return
	end
	recordHistory("Apply Material", function()
		for _, part in ipairs(parts) do
			part.Material = material
			pcall(function()
				part.MaterialVariant = variantName
			end)
		end
	end)
	local label = if variantName ~= "" then string.format("%s (%s)", material.Name, variantName) else material.Name
	statusLabel.Text = string.format("Applied %s to %d part(s)", label, #parts)
end

local function refreshList()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local query = string.lower(searchBox.Text)
	local order = 0

	-- 1. MaterialVariant instances in MaterialService
	local variants = {}
	for _, child in ipairs(MaterialService:GetDescendants()) do
		if child:IsA("MaterialVariant") then
			table.insert(variants, child)
		end
	end
	table.sort(variants, function(a, b)
		return a.Name < b.Name
	end)

	for _, variant in ipairs(variants) do
		local hay = string.lower(variant.Name .. " " .. variant.BaseMaterial.Name)
		if query == "" or string.find(hay, query, 1, true) then
			order += 1
			local row = Instance.new("Frame")
			row.Size = UDim2.new(1, -8, 0, 28)
			row.BackgroundColor3 = palette.bg
			row.BorderSizePixel = 0
			row.LayoutOrder = order
			row.Parent = scroll

			local applyBtn = Instance.new("TextButton")
			applyBtn.Size = UDim2.new(1, -60, 1, 0)
			applyBtn.BackgroundTransparency = 1
			applyBtn.Font = Enum.Font.SourceSansSemibold
			applyBtn.TextSize = 13
			applyBtn.TextColor3 = palette.text
			applyBtn.TextXAlignment = Enum.TextXAlignment.Left
			applyBtn.TextTruncate = Enum.TextTruncate.AtEnd
			applyBtn.Text = string.format(" [Variant] %s (%s)", variant.Name, variant.BaseMaterial.Name)
			applyBtn.Parent = row
			applyBtn.MouseButton1Click:Connect(function()
				applyMaterial(variant.BaseMaterial, variant.Name)
			end)

			local selBtn = Instance.new("TextButton")
			selBtn.Size = UDim2.new(0, 54, 0, 22)
			selBtn.Position = UDim2.new(1, -56, 0, 3)
			selBtn.BackgroundColor3 = palette.button
			selBtn.BorderSizePixel = 0
			selBtn.Font = Enum.Font.SourceSans
			selBtn.TextSize = 12
			selBtn.TextColor3 = palette.text
			selBtn.Text = "Select"
			selBtn.Parent = row
			selBtn.MouseButton1Click:Connect(function()
				Selection:Set({ variant })
			end)
		end
	end

	-- 2. Built-in Enum.Material items
	local materials = Enum.Material:GetEnumItems()
	table.sort(materials, function(a, b)
		return a.Name < b.Name
	end)

	for _, mat in ipairs(materials) do
		if query == "" or string.find(string.lower(mat.Name), query, 1, true) then
			order += 1
			local btn = Instance.new("TextButton")
			btn.Size = UDim2.new(1, -8, 0, 26)
			btn.BackgroundColor3 = palette.bg
			btn.BorderSizePixel = 0
			btn.Font = Enum.Font.SourceSans
			btn.TextSize = 13
			btn.TextColor3 = palette.text
			btn.TextXAlignment = Enum.TextXAlignment.Left
			btn.Text = " " .. mat.Name
			btn.LayoutOrder = order
			btn.Parent = scroll
			btn.MouseButton1Click:Connect(function()
				applyMaterial(mat, "")
			end)
		end
	end
end

newVariantBtn.MouseButton1Click:Connect(function()
	local created: MaterialVariant? = nil
	recordHistory("Create MaterialVariant", function()
		local mv = Instance.new("MaterialVariant")
		mv.Name = "CustomMaterialVariant"
		mv.BaseMaterial = Enum.Material.Plastic
		mv.Parent = MaterialService
		created = mv
	end)
	if created then
		Selection:Set({ created })
	end
	refreshList()
end)

refreshBtn.MouseButton1Click:Connect(refreshList)
searchBox:GetPropertyChangedSignal("Text"):Connect(refreshList)

local connections = {}
table.insert(connections, toggleButton.Click:Connect(function()
	widget.Enabled = not widget.Enabled
end))
table.insert(connections, widget:GetPropertyChangedSignal("Enabled"):Connect(function()
	toggleButton:SetActive(widget.Enabled)
	if widget.Enabled then
		refreshList()
	end
end))

plugin.Unloading:Connect(function()
	for _, conn in ipairs(connections) do
		conn:Disconnect()
	end
end)
