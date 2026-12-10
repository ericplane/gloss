--!strict
-- The entries fixture: a package documented in its docs folder (docs/api).

local Data = {}

local Server = {}

Server.Reason = {
	Timeout = "timeout",
	Kicked = "kicked",
}

function Server.Start(port: number): boolean
	return port > 0
end

--[=[
	Stops the server.

	@param reason string -- Why it stopped.
]=]
function Server.Stop(reason: string) end

--- Flushes the queue; see [Server.Start].
function Server.Flush(): number
	return 0
end

--[=[
	Checks the connection.

	Longer text about it.
]=]
function Server.Ping(): boolean
	return true
end

-- A plain note for maintainers.
function Server.Close() end

--[=[
	Sends a message to every player.

	It goes out in one batch.
]=]
--- Sends a message to everyone.
function Server.Broadcast(message: string) end

function Server.Debug() end

function Server.Reset() end

--- Counts the players.
function Server.Count(): number
	return 0
end

function Server.Drain() end

--- @within Server
function Data.kick(player: Player) end

--[=[
	@within Server
	@yields

	Bans a player for good.

	Their data is kept.
]=]
--- Bans a player.
function Data.ban(player: Player) end

--[=[
	Mutes a player.

	@within Server
]=]
--- Mutes a player for a while.
--- @within Server
function Data.mute(player: Player) end

--[=[
	@ignore

	Not ready yet.
]=]
function Server.Secret() end

return Server
