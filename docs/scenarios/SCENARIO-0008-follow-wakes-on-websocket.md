# SCENARIO-0008: WebSocket messages wake `follow` up

- Test: `websocket_messages_wake_follow_up` in `tests/e2e.rs`

## Given

- As in SCENARIO-0007.

## When

1. `gled follow --json --interval 60s --websocket` in the background
2. `gled ci run --yes`

## Then

- The same events arrive within 45 s, which polling every 60 s could not do.
