--!strict
export type Counter = {
	Count: number,
	Add: (self: Counter, amount: number) -> number,
}

local Counter = {}

local function add(self: Counter, amount: number): number
	self.Count += amount
	return self.Count
end

-- Documented by hand: `@function new`.
Counter.new = function(start: number): Counter
	return { Count = start, Add = add }
end

-- Typed `any`, so consumers get no checking.
Counter.Loose = nil :: any

-- Documented by hand: the docs say it takes `nil` too, which it does not.
Counter.describe = function(c: Counter): string
	return tostring(c.Count)
end

-- Documented by hand, returning a type nothing defines.
Counter.reset = function(c: Counter)
	c.Count = 0
end

return Counter
