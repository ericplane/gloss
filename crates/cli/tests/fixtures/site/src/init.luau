--[=[
	@class Lantern

	A light for your game. Make one with [Lantern.new], then read
	[how to install it](/install/).
]=]
local Lantern = {}
Lantern.__index = Lantern

--[=[
	@within Lantern
	@type Color "warm" | "cool"

	The color of a lantern's light.
]=]
export type Color = "warm" | "cool"

--[=[
	@within Lantern
	@interface Options
	.color Color? -- The light's color; warm by default.
	.range number? -- How far the light reaches, in studs.

	What [Lantern.new] takes.
]=]
export type Options = {
	color: Color?,
	range: number?,
}

--- A lantern, as [Lantern.new] makes it.
export type Lantern = typeof(setmetatable({} :: { Brightness: number, Color: Color }, Lantern))

--- Makes a lantern that is off.
--- @param options Options? -- How the light looks.
--- @return Lantern
function Lantern.new(options: Options?): Lantern
	local color: Color = if options and options.color then options.color else "warm"
	return setmetatable({ Brightness = 0, Color = color }, Lantern)
end

--[=[
	Turns the light on, and yields until the bulb warms up.

	@yields
	@server
]=]
function Lantern:TurnOn(): ()
	self.Brightness = 1
end

--[=[
	Changes the light's color. Returns whether it changed.

	@client
	@param color Color -- The new color.
	@return boolean
]=]
function Lantern:SetColor(color: Color): boolean
	local changed = self.Color ~= color
	self.Color = color
	return changed
end

--[=[
	Turns the light on.

	@deprecated 2.0 -- Use [Lantern.TurnOn] instead.
]=]
function Lantern:Light(): ()
	self:TurnOn()
end

return Lantern
