--[=[
	@class Net
	The networking library.
]=]
local Net = {}

--- Starts the server.
function Net.Start(port: number): boolean
	return port > 0
end

function Net.Stop(reason: string) end

function Net.Flush(): number
	return 0
end

--[=[
	Sends a packet.
]=]
function Net.Send(packet: buffer) end

local Server = {}
Net.Server = Server

function Server.Kick(player: Player, reason: string?) end

return Net
