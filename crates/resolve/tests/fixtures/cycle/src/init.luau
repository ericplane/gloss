local A = require(script.A)
local M = { A = A }
function M.loop()
	return M.loop()
end
M.self = M
return M
