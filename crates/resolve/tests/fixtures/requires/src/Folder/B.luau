local Sibling = require("./Sibling")
local Up = require("../A")
local Parent = require(script.Parent.Parent.C)

return {
	b = function() end,
	Sibling = Sibling,
	Up = Up,
	Parent = Parent,
}
