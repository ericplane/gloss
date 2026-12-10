local Types = require(script.Types)
local Class = require(script.Class)

export type Point = Types.Point
export type Alias = Types.Alias
export type Local = {
	--- The x coordinate.
	x: number,
	read y: string,
	method: (self: Local, n: number) -> boolean,
	callback: (n: number) -> (),
}
export type function Pick(t: type): type
	return t
end
type Hidden = { secret: number }

--[=[
	@class Lib
	The library.
]=]
local Lib = {}

--- The class.
Lib.Class = Class
Lib.Frozen = table.freeze({
	One = 1,
	Two = "two",
})
Lib.Util = require(script.Util)

local Nested = {
	Deep = {
		fn = function() end,
	},
}
Lib.Nested = Nested

function Lib.Nested.Deep.more(): () end

function Lib.Implicit.Sub.leaf() end

Lib.Casted = Lib.Util :: any
Lib.Typed = {
	known = function() end,
} :: Types.Shape

local Seams = Lib :: any
Seams._hidden = function() end
Seams.viaAlias = function() end

function Lib.make()
	local api = {}
	function api.go(): string
		return "go"
	end
	return api
end

--- Doubles a number.
function Lib.plain(x: number): number
	return x * 2
end

Lib.renamed = Lib.plain

local Store = {}
Store.__index = Store
function Store.get(self, key: string): any
	return nil
end
Lib.Store = Store

setmetatable(Lib, {
	__call = function(_self, n: number): number
		return n
	end,
})

type Options = {
	--- How many.
	count: number,
}
type T = { unused: true }

--- Takes options.
function Lib.configure(options: Options, point: Types.Point): Types.Result
	return nil :: any
end

function Lib.identity<T>(value: T): T
	return value
end

Lib.handle = require(script.Hidden).handle
export type Obj = Types.Obj

return Lib
