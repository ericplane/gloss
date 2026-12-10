-- The example library, used by the tests.
local Lib = {}

--[=[
	Moves the thing somewhere else.

	Longer notes.
]=]
-- Goes somewhere.
function Lib.go(): ()
end

--[=[
	Builds it.
]=]
--[[ Builds a thing. ]]
function Lib.build(): ()
end

-- Stops everything.
function Lib.stop(): ()
end

-- selene: allow(unused_variable)
function Lib.quiet(): ()
end

-- Reads the value.
-- selene: allow(shadowing)
function Lib.read(): ()
end

-- local cache = build(options)
function Lib.coded(): ()
end

-- TODO: write docs
function Lib.todo(): ()
end

--- Triple-dash doc.
function Lib.triple(): ()
end

-- Detached by a blank line.

function Lib.detached(): ()
end

--------------------------------------------------------------------------------
-- Helpers
--------------------------------------------------------------------------------
function Lib.banner(): ()
end

--[[ Block one-liner. ]]
function Lib.block(): ()
end

--- A doc comment.
-- Not a summary: the doc is a `---` group, so this line joins nothing.
function Lib.mixed(): ()
end

-- helpers
function Lib.labeled(): ()
end

return Lib
