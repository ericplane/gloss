local Shapes = require(script.Shapes)

export type Circle = Shapes.Circle

--[=[
	@within Lib
	@interface Options
	Settings for [Lib.run].
	.count number -- How many times.
	.label string -- Shown to users.
]=]
export type Options = {
	count: number,
	label: string?,
	read id: string,
}

export type Bare = { n: number }

--- A point on the grid.
export type Point = { x: number, y: number }

--- How wide something is.
--- @tag Geometry
export type Size = { w: number }

--- How much ground something covers, measured in studs.
--- The second line goes on about it.
--- So does the third.
--- And the fourth makes it more than a summary.
export type Area = { a: number }

--[=[
	@within Lib
	@type Count
	How many, typed by the code.
]=]
export type Count = number

type Internal = { secret: number }

export type Ring = { inner: Shapes.Circle, outer: Shapes.Circle }

--[=[
	@class Lib
	Shapes and options.
]=]
local Lib = {}

--[=[
	Runs with the options.
	@param options Options -- What to run with.
	@return Circle -- The result.
]=]
function Lib.run(options: Options): Circle
	return nil :: any
end

function Lib.make(): Internal
	return nil :: any
end

--[=[
	@within Lib
	@type Mode "fast" | "slow"
	A mode with no code.
]=]

--[=[
	@within Lib
	@type Ghost
	Declared only here, with no type.
]=]

--[=[
	@interface Point
	@tag Geometry
	.x number -- Across.
	.y number -- Down.
	Where something sits on the grid, in studs.
]=]

--[=[
	@interface Size
	.w number -- Width.
	Width only.
]=]

--[=[
	@interface Area
	.a number -- The area.
	Covered ground.
]=]

--[=[
	@within Lib
	@function pair
	@return number -- The first.
	@return string -- The second.
]=]

--[=[
	Splits a value.
	@param value string -- Ignored by name, matched by position.
	@return number -- The count.
	@return string -- The rest.
]=]
function Lib.split(text: string): (number, string)
	return 1, text
end

function Lib.pack(...: number): ...number
	return ...
end

function Lib.generic<T>(value: T): (T, () -> (number, string))
	return value, nil :: any
end

--- Types through the `Shapes` module read as the docs name them.
function Lib.circle(radius: number, near: Shapes.Square?): Shapes.Circle
	return nil :: any
end

--- A unit circle.
Lib.unit = { radius = 1 } :: Shapes.Circle

return Lib
