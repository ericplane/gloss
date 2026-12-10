--[=[
	@class Lib
	The library. Start with [Lib.add]; see also [Missing.thing], but not `[Lib.add]` in code.

	```lua
	-- [Lib.inFence] is code
	```

	- [ ] [Lib.add] behind a task box is a link, the box is not
	- [text](https://example.com), [text][ref] and t[Lib.add] are not links

	[ref]: https://example.com
	[Lib.helper]: a line that starts with a link is prose.
]=]
local Lib = {}

--[=[
	Adds two numbers.

	@param a number -- The first.
	@param b -- The second.
	@return -- The sum.
]=]
function Lib.add(a: number, b: number): number
	return a + b
end

--- Multiplies two numbers.
function Lib.mul(a: number, b: number): number
	return a * b
end

--[=[
	Removed from the docs.
	@ignore
]=]
function Lib.hidden() end

--[=[
	Internal helper.
	@private
]=]
function Lib.helper() end

function Lib._raw() end

-- Not public, so this comment is ignored.
local function secret() end

--[=[
	@within Lib
	@function declared
	Made at runtime.
	@param n number -- How many.
	@return string -- The text.
]=]

--[=[
	@within Nowhere
	@function lost
]=]

--[=[
	@function floating
	No within.
]=]

--[=[
	@within Lib
	@function add
	A second doc for add.
]=]

--[=[
	@within Lib
	@function mul
	@param a number -- The first factor.
	@param b number -- The second factor.
	Multiplies `a` by `b`; the long form lives here.
]=]

--[=[
	@within Lib
	@function vague
	Returns something.
	@return -- Something, of no stated type.
]=]

local _ = secret

return Lib
