# Counter

```lua
local Counter = require(ReplicatedStorage.Packages.Counter)
local sum: number = Counter.add(1, 2)
print(Counter.label({ Start = sum }))
```

A type error:

```lua
local Counter = require(ReplicatedStorage.Packages.Counter)
local text: string = Counter.add(1, 2)
```

In an admonition:

!!! note
    ```lua
    local Counter = require(ReplicatedStorage.Packages.Counter)
    print(Counter.add(1, "two"))
    ```

Expected errors:

```lua fails
local Counter = require(ReplicatedStorage.Packages.Counter)
Counter.add("x", 1)
```

```lua
local Counter = require(ReplicatedStorage.Packages.Counter)
local n: string = Counter.add(1, 2) --! error
local ok: number = Counter.add(1, 2) --! error
```

A module placed by its header comment, and a block that requires it:

```lua
-- ReplicatedStorage/Shared/Settings.luau
return { Volume = 0.5 }
```

```lua
local Settings = require(ReplicatedStorage.Shared.Settings)
local volume: string = Settings.Volume
```

Fragments, placeholders and a module nothing defines:

```lua
Start = 1,
Step = 2,
```

```lua
local function onReady()
	...
end
local Missing = require(ReplicatedStorage.Shared.Missing)
Missing.anything(player)
```

```lua
local broken = (
```
