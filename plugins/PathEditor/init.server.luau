-- Built-in Studio Plugin: Path2D Editor
-- Inspects, adds, edits, and removes Path2DControlPoint entries on selected Path2D instances.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local Selection = game:GetService("Selection")

local TOOLBAR_NAME = "UI"
local WIDGET_ID = "CleanRoom_PathEditor"

local palette = {
	bg = Color3.fromRGB(37, 37, 38),
	panel = Color3.fromRGB(46, 46, 48),
	input = Color3.fromRGB(30, 30, 32),
	border = Color3.fromRGB(68, 68, 72),
	text = Color3.fromRGB(235, 235, 238),
	muted = Color3.fromRGB(165, 165, 172),
	accent = Color3.fromRGB(0, 122, 204),
	button = Color3.fromRGB(60, 60, 64),
	danger = Color3.fromRGB(196, 62, 62),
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
		palette.danger = p.Danger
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
		warn("[PathEditor]", err)
	end
end

local toolbar = plugin:CreateToolbar(TOOLBAR_NAME)
local toggleButton = toolbar:CreateButton(
	"PathEditorToggle",
	"Inspect and edit Path2D control points on selected Path2D instances",
	"",
	"Path2D Editor"
)
toggleButton.ClickableWhenViewportHidden = true

local widgetInfo = DockWidgetPluginGuiInfo.new(
	Enum.InitialDockState.Float,
	false,
	false,
	380,
	430,
	300,
	320
)
local widget = plugin:CreateDockWidgetPluginGui(WIDGET_ID, widgetInfo)
widget.Title = "Path2D Editor"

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

local statusLabel = Instance.new("TextLabel")
statusLabel.Size = UDim2.new(1, 0, 0, 20)
statusLabel.BackgroundTransparency = 1
statusLabel.Font = Enum.Font.SourceSansBold
statusLabel.TextSize = 14
statusLabel.TextColor3 = palette.text
statusLabel.TextXAlignment = Enum.TextXAlignment.Left
statusLabel.Text = "Select a Path2D instance"
statusLabel.LayoutOrder = 1
statusLabel.Parent = root

local topRow = Instance.new("Frame")
topRow.Size = UDim2.new(1, 0, 0, 26)
topRow.BackgroundTransparency = 1
topRow.LayoutOrder = 2
topRow.Parent = root

local topLayout = Instance.new("UIListLayout")
topLayout.FillDirection = Enum.FillDirection.Horizontal
topLayout.Padding = UDim.new(0, 4)
topLayout.SortOrder = Enum.SortOrder.LayoutOrder
topLayout.Parent = topRow

local function makeTopBtn(text: string, widthScale: number, primary: boolean, order: number): TextButton
	local btn = Instance.new("TextButton")
	btn.Size = UDim2.new(widthScale, -3, 1, 0)
	btn.BackgroundColor3 = if primary then palette.accent else palette.button
	btn.BorderSizePixel = 0
	btn.Font = Enum.Font.SourceSansSemibold
	btn.TextSize = 13
	btn.TextColor3 = palette.text
	btn.Text = text
	btn.LayoutOrder = order
	btn.Parent = topRow
	return btn
end

local addPointBtn = makeTopBtn("+ Add Point", 0.34, true, 1)
local newPathBtn = makeTopBtn("New Path2D", 0.34, false, 2)
local closedBtn = makeTopBtn("Closed: Off", 0.32, false, 3)

local scroll = Instance.new("ScrollingFrame")
scroll.Size = UDim2.new(1, 0, 1, -148)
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

local editorFrame = Instance.new("Frame")
editorFrame.Size = UDim2.new(1, 0, 0, 86)
editorFrame.BackgroundColor3 = palette.panel
editorFrame.BorderColor3 = palette.border
editorFrame.BorderSizePixel = 1
editorFrame.LayoutOrder = 4
editorFrame.Parent = root

local edPad = Instance.new("UIPadding")
edPad.PaddingTop = UDim.new(0, 6)
edPad.PaddingBottom = UDim.new(0, 6)
edPad.PaddingLeft = UDim.new(0, 6)
edPad.PaddingRight = UDim.new(0, 6)
edPad.Parent = editorFrame

local edList = Instance.new("UIListLayout")
edList.Padding = UDim.new(0, 4)
edList.SortOrder = Enum.SortOrder.LayoutOrder
edList.Parent = editorFrame

local function makeCoordRow(label: string, order: number): (TextBox, TextBox)
	local row = Instance.new("Frame")
	row.Size = UDim2.new(1, 0, 0, 22)
	row.BackgroundTransparency = 1
	row.LayoutOrder = order
	row.Parent = editorFrame

	local lbl = Instance.new("TextLabel")
	lbl.Size = UDim2.new(0.36, 0, 1, 0)
	lbl.BackgroundTransparency = 1
	lbl.Font = Enum.Font.SourceSans
	lbl.TextSize = 12
	lbl.TextColor3 = palette.muted
	lbl.TextXAlignment = Enum.TextXAlignment.Left
	lbl.Text = label
	lbl.Parent = row

	local xBox = Instance.new("TextBox")
	xBox.Size = UDim2.new(0.3, -2, 1, 0)
	xBox.Position = UDim2.fromScale(0.36, 0)
	xBox.BackgroundColor3 = palette.input
	xBox.BorderColor3 = palette.border
	xBox.BorderSizePixel = 1
	xBox.ClearTextOnFocus = false
	xBox.Font = Enum.Font.SourceSans
	xBox.TextSize = 12
	xBox.TextColor3 = palette.text
	xBox.Text = "0.5"
	xBox.Parent = row

	local yBox = Instance.new("TextBox")
	yBox.Size = UDim2.new(0.3, -2, 1, 0)
	yBox.Position = UDim2.fromScale(0.68, 0)
	yBox.BackgroundColor3 = palette.input
	yBox.BorderColor3 = palette.border
	yBox.BorderSizePixel = 1
	yBox.ClearTextOnFocus = false
	yBox.Font = Enum.Font.SourceSans
	yBox.TextSize = 12
	yBox.TextColor3 = palette.text
	yBox.Text = "0.5"
	yBox.Parent = row

	return xBox, yBox
end

local posXBox, posYBox = makeCoordRow("Position (Scale X, Y)", 1)
local tanXBox, tanYBox = makeCoordRow("RightTangent (X, Y)", 2)

local applyPointBtn = Instance.new("TextButton")
applyPointBtn.Size = UDim2.new(1, 0, 0, 22)
applyPointBtn.BackgroundColor3 = palette.accent
applyPointBtn.BorderSizePixel = 0
applyPointBtn.Font = Enum.Font.SourceSansSemibold
applyPointBtn.TextSize = 12
applyPointBtn.TextColor3 = palette.text
applyPointBtn.Text = "Update Selected Control Point"
applyPointBtn.LayoutOrder = 3
applyPointBtn.Parent = editorFrame

local selectedPointIndex: number? = nil

local function getSelectedPath(): Path2D?
	for _, inst in ipairs(Selection:Get()) do
		if inst:IsA("Path2D") then
			return inst
		end
	end
	return nil
end

local function refresh()
	for _, child in ipairs(scroll:GetChildren()) do
		if child:IsA("GuiObject") then
			child:Destroy()
		end
	end

	local path = getSelectedPath()
	if not path then
		statusLabel.Text = "Select a Path2D (or click New Path2D)"
		closedBtn.Text = "Closed: -"
		selectedPointIndex = nil
		return
	end

	local okPts, pts = pcall(function()
		return path:GetControlPoints()
	end)
	local points = if okPts and type(pts) == "table" then pts else {}

	statusLabel.Text = string.format("%s (%d control points)", path.Name, #points)
	closedBtn.Text = if path.Closed then "Closed: On" else "Closed: Off"

	if selectedPointIndex and selectedPointIndex > #points then
		selectedPointIndex = if #points > 0 then #points else nil
	elseif not selectedPointIndex and #points > 0 then
		selectedPointIndex = 1
	end

	for idx, cp in ipairs(points) do
		local row = Instance.new("Frame")
		row.Size = UDim2.new(1, -8, 0, 26)
		row.BackgroundColor3 = if idx == selectedPointIndex then palette.accent else palette.bg
		row.BorderSizePixel = 0
		row.LayoutOrder = idx
		row.Parent = scroll

		local selBtn = Instance.new("TextButton")
		selBtn.Size = UDim2.new(1, -50, 1, 0)
		selBtn.BackgroundTransparency = 1
		selBtn.Font = Enum.Font.Code
		selBtn.TextSize = 12
		selBtn.TextColor3 = palette.text
		selBtn.TextXAlignment = Enum.TextXAlignment.Left
		selBtn.Text = string.format(" #%d (%.2f, %.2f)", idx, cp.Position.X.Scale, cp.Position.Y.Scale)
		selBtn.Parent = row
		selBtn.MouseButton1Click:Connect(function()
			selectedPointIndex = idx
			refresh()
		end)

		local delBtn = Instance.new("TextButton")
		delBtn.Size = UDim2.new(0, 44, 0, 20)
		delBtn.Position = UDim2.new(1, -46, 0, 3)
		delBtn.BackgroundColor3 = palette.danger
		delBtn.BorderSizePixel = 0
		delBtn.Font = Enum.Font.SourceSans
		delBtn.TextSize = 11
		delBtn.TextColor3 = palette.text
		delBtn.Text = "Del"
		delBtn.Parent = row
		delBtn.MouseButton1Click:Connect(function()
			recordHistory("Remove Path2D Control Point", function()
				table.remove(points, idx)
				path:SetControlPoints(points)
			end)
			refresh()
		end)
	end

	if selectedPointIndex and points[selectedPointIndex] then
		local cp = points[selectedPointIndex]
		posXBox.Text = string.format("%.3f", cp.Position.X.Scale)
		posYBox.Text = string.format("%.3f", cp.Position.Y.Scale)
		tanXBox.Text = string.format("%.3f", cp.RightTangent.X.Scale)
		tanYBox.Text = string.format("%.3f", cp.RightTangent.Y.Scale)
	end
end

addPointBtn.MouseButton1Click:Connect(function()
	local path = getSelectedPath()
	if not path then
		return
	end
	recordHistory("Add Path2D Control Point", function()
		local pts = path:GetControlPoints()
		local nextX = math.clamp(0.15 + #pts * 0.15, 0.05, 0.95)
		local nextY = if (#pts % 2 == 0) then 0.35 else 0.65
		table.insert(pts, Path2DControlPoint.new(UDim2.fromScale(nextX, nextY)))
		path:SetControlPoints(pts)
		selectedPointIndex = #pts
	end)
	refresh()
end)

newPathBtn.MouseButton1Click:Connect(function()
	local created: Path2D? = nil
	recordHistory("Create Path2D", function()
		local sel = Selection:Get()
		local parent: Instance = if #sel > 0 then sel[1] else game:GetService("StarterGui")
		local p = Instance.new("Path2D")
		p.Name = "Path2D"
		p.Parent = parent
		pcall(function()
			p:SetControlPoints({
				Path2DControlPoint.new(UDim2.fromScale(0.1, 0.5)),
				Path2DControlPoint.new(UDim2.fromScale(0.5, 0.25)),
				Path2DControlPoint.new(UDim2.fromScale(0.9, 0.5)),
			})
		end)
		created = p
	end)
	if created then
		Selection:Set({ created })
	end
	refresh()
end)

closedBtn.MouseButton1Click:Connect(function()
	local path = getSelectedPath()
	if not path then
		return
	end
	recordHistory("Toggle Path2D Closed", function()
		path.Closed = not path.Closed
	end)
	refresh()
end)

applyPointBtn.MouseButton1Click:Connect(function()
	local path = getSelectedPath()
	if not path or not selectedPointIndex then
		return
	end
	local px = tonumber(posXBox.Text) or 0.5
	local py = tonumber(posYBox.Text) or 0.5
	local tx = tonumber(tanXBox.Text) or 0
	local ty = tonumber(tanYBox.Text) or 0

	recordHistory("Edit Path2D Control Point", function()
		local pts = path:GetControlPoints()
		if pts[selectedPointIndex] then
			local leftTan = UDim2.fromScale(-tx, -ty)
			local rightTan = UDim2.fromScale(tx, ty)
			pts[selectedPointIndex] = Path2DControlPoint.new(UDim2.fromScale(px, py), leftTan, rightTan)
			path:SetControlPoints(pts)
		end
	end)
	refresh()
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
