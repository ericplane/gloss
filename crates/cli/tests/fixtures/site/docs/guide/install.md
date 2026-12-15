---
sidebar_position: 2
---

# Install

Add Lantern to your project:

```toml title="wally.toml"
[dependencies]
Lantern = "me/lantern@1.0.0"
```

Then require it:

```luau
local Lantern = require(ReplicatedStorage.Packages.Lantern)
local lamp = Lantern.new({ color = "cool" })
lamp:TurnOn()
```

![How a lantern works](../assets/diagram.svg)

| Step | What happens |
| --- | --- |
| `new` | The lantern is made, off. |
| `TurnOn` | The light comes on. |

- [x] Install
- [ ] Light a lantern

Lanterns are old.[^old]

[^old]: Very old.

> [!WARNING]
> Lanterns get hot.

## Next steps {#next}

Read about [events](advanced/events.md#order) or go [back](./index.md).
