local Root = require(script.Parent)
local A = { Root = Root }
function A.f()
	return A.f()
end
return A
