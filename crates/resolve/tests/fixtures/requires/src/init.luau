-- Every require form the resolver understands.
local A = require(script.A)
local B = require(script.Folder.B)
local C = require(script:WaitForChild("C"))
local D = require("@self/D")
local Lib = require("@Lib")
local Deep = require(script:FindFirstChild("Nested").Deep)
local Here = script
local ViaLocal = require(Here.A)

local Promise = require(script.Parent.Packages.Promise)
local Signal = require(game:GetService("ReplicatedStorage").Packages.Signal)
local Ext = require("@Ext/thing")
local Missing = require(script.Missing)
local Dynamic = require(script[string.lower("A")])
local Bare = require("plain")
local WrongCase = require(script.a)

return {
	A = A,
	B = B,
	C = C,
	D = D,
	Lib = Lib,
	Deep = Deep,
	ViaLocal = ViaLocal,
	Promise = Promise,
	Signal = Signal,
	Ext = Ext,
	Missing = Missing,
	Dynamic = Dynamic,
	Bare = Bare,
	WrongCase = WrongCase,
}
