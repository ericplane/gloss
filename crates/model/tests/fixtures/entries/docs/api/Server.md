# `Server`

@server

The server half of the fixture.

## Lifecycle

### `Server.Flush`

```luau signature
function Server.Flush(): number
```

Flushes the queue; see [Server.Start].

Everything queued is sent, then the queue is empty.

### `Server.Start`

```luau signature
function Server.Start(port: number, host: string): boolean
```
<!-- gloss: signature changed, was: function Server.Start(port: number): boolean -->

Starts the server.

@param port number -- The port to listen on.
@return boolean -- Whether it started.
@yields

### `Server.Count`

```luau signature
function Server.Count(): number
```

### `Server.Drain`

## Unsorted

### `Server.Stop`

Stops everything. This entry conflicts with the comment in source.

### `Server.Ping`

### `Server.Close`

Closes the server.

### `Server.kick`

Kicks a player.

### `Server.Strat`

A typo for Start.

### `Server.Announce`

@function

Announces a message.

@param message string -- What to say.

### `Nowhere.Thing`

@function

Has no container.

### `type Server.Options`

@interface
.port number -- The port.

Options for the server.

### `Server.Reason`

### `Server.Reason.Timeout`

The request timed out.

### ``

Text under an empty heading.
