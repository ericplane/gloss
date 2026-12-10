--[=[
	@class Class
]=]
local Class = {}
Class.__index = Class

function Class.new(name: string)
	return setmetatable({ name = name }, Class)
end

function Class:greet(greeting: string?): string
	return self.name
end

return Class
