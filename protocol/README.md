# Windolive protocol

`windolive-protocol.v1.json` is the client-brain wire contract as JSON Schema
(draft 2020-12). One WebSocket per session at `ws://127.0.0.1:8765/v1/session`.
Each text frame is one JSON envelope `{type, id, session, ts, data}` and
validates against the schema; binary frames carry media with a 13-byte header
(`x-media`).

## What the file holds

- `$defs/Envelope`: the envelope, the list of event types, and which `data`
  schema each type uses. Brain frames always carry `id`, `session` and `ts`.
- One `$defs` entry per payload, with `x-events` (the event names that use it),
  `x-direction` (`client-to-brain` or `brain-to-client`), `x-swift` (the
  Swift type) and `examples`.
- `x-media`, `x-modes` (`dry-run` is the default), `x-capabilities`,
  `x-client-errors` and `x-observed-via`: the enumerations clients share.
- `x-draw`: drawing on screen (shapes, ink, the answer card): the lines, options,
  limits and user controls. The Windows client draws `point`, `circle`,
  `arrow`, `highlight` and `clear`, which need no capability; it does not send
  `draw` for the rest.

Unknown fields are rejected (`additionalProperties: false`), so a field added
on one side and not here fails the tests.

## Who checks it

| Implementation | Test |
|---|---|
| Python brain | `tests/test_protocol_spec.py`: the events the brain receives and emits match the spec, emitted keyword fields are known, every frame of a fake dry-run session validates, the media header and modes match |
| Swift client | `tests/test_protocol_spec.py` reads `Protocol.swift` (events, fields, JSON types, what may be null); `ProtocolSpecTests.swift` decodes every example into the Swift types |
| Rust clients | `clients/core/tests/spec.rs`: events, media header, modes, client payload keys, brain examples parse |
| Rust brain | `clients/protocol/tests/spec.rs`: every client example decodes for each of its events, every payload accepts all of its schema's properties and rejects unknown ones |

`make test-protocol` runs all four.

## Changing the protocol

1. Edit the schema first, with an example for any new payload.
2. Update the brain, the Swift client and `clients/protocol/src/` (`lib.rs`
   for the clients, `brain.rs` for what the brain receives).
3. `make test-protocol`. A new optional field keeps v1; removing or renaming a
   field, or changing what a field means, needs v2 at a new path.

## Rules every client keeps

- Dry-run is the default mode: plan every event, post nothing.
- Guide mode never acts: the client itself refuses every input-posting line
  (click, press, type, element lines) in a guide session, whatever the brain sends.
- `session.create.platform` (`macos`, `windows`, `linux`; absent: the brain
  assumes its own OS) tells the brain which keyboard to plan for: ctrl
  shortcuts on Windows and Linux, where `cmd` is the Windows or Super key.
- Full-screen capture is the default; Private mode binds to one app instance
  (pid plus start time) and fails closed (no window, no frame; a foreign frame
  or a reused pid stops capture for good).
- Accessibility reads only the bound target. Secure text fields and everything
  under them are never read or listed. Another app's name never goes to the
  brain (`client.state.frontmost_app` is the target's name or null).
- Full screen: `ax.result` holds the controls of the app in front and the id
  of that table (`table`). An element line (`press #N`) carries the id back;
  the client refuses it with `stale_target` once another app is in front or
  the element moved, changed or went away.
- A client never holds up its session for a program that does not answer.
  `ax.query.wait_ms` is how long the brain waits; past it the client answers
  with `unread: true` (`ax.elements` has the same field), and the brain works
  from the picture. A line refused with `app_busy` never began. `app_slow`
  means that it was given to the program, which has not answered: it may still
  happen, so it is never simply sent again.
- `input.text.append.wrong` says the request before was done wrong: the brain
  stops what runs and does not run that phrase the same way again. With an
  empty text nothing else starts.
- Esc twice stops everything (`computer.input.nack` with scope `escape`). A client
  that draws clears its drawings on one Esc and says so (`draw.event` cleared).
- Drawings never post input and are never drawn over a password field.
- A client without UI denies every `confirm.request`.
- The brain listens on loopback only unless the user opts into a remote brain.

## Saved routines

A client that owns local routines advertises `routines` in `session.create`.
Wait for `session.created.routines == true` before sending `routines.set`.
That message replaces the named plans in this session only. An empty list
clears them. Registration never starts a task or reads another client's files.

In Private mode, the last `task.updated` for a successful, user-started
planner task can include a `routine` candidate. Offer it for review before
saving. A done status alone is insufficient. Each step names a role and
label, or explicitly returns control to the planner. A search step references
a one-based word in the original request. No element numbers, coordinates,
field values or raw typing commands belong in a routine. A single left click
can become a press on the named element under it. For other gestures the
element, when known, is only a hint for the planner.

The user can type or say `run <name>` in the same target app. An explicit Run
button sets `input.text.append.routine_only` to reject a missing routine
instead of treating the stale name as a new request. A unique,
enabled target in the current table goes through normal safety checks,
confirmation and client acknowledgment. An unresolved step passes the
original request and progress to the configured planner. A denial, a stop
or an uncertain acknowledgment ends the run. Guide never acts. Clients
without this capability keep the ordinary task flow.

## Requests that wait their turn

A client that sends the `queue` capability may send `input.text.append` or
speech while a job runs. The request then waits, and requests run one after
another in the order they were made. `queue.updated` carries how many wait
and the words of the next one, after every change.

- A stop (the stop word, `computer.input.nack`, the "got me wrong" flag)
  ends the running job and empties the queue.
- "undo" said while a job runs stops that job and nothing else. What waits
  still runs.
- "forget the rest" empties the queue and leaves the running job alone.
- A request that only sets the volume or the screen's brightness runs at
  once. Its `computer.commands` line carries a `cmd_id` that starts with
  `q_`, beside the running job's own commands, and is acknowledged like any
  other.
- The same command as the running request or a waiting one is not added
  again, in whatever words it is said. Steps that are meant to repeat
  (louder, brighter, the next tab, undo) are always added.
- "cancel" with the name of one waiting request takes that one back; it
  never runs.
- While `confirm.request` is open, "yes" or "no" in words is neither an
  answer nor a new request: only `confirm.reply` answers it.
- After a job that ended with a question to the user, the next request is
  taken as the answer and runs before what waits.

Without the capability a request made while a job runs is refused, as before.

When the connection a job belongs to drops in the middle of it, the job
ends. The brain sends `error` with code `cut`, or a `say` in the app's next
session, that names what was done and what was not. Nothing is repeated on
its own after a reconnect.

### What the app does by itself

The app tells the brain's control endpoint (`~/.windolive/control-<port>`)
that something happened, with `{"op": "entry", "kind": ...}`: `settings`,
`teach_start`, `teach_end`, `lesson_saved` or `missed`. Only the kind is
sent, never a setting, a key or the person's words. Between `teach_start`
and `teach_end` other programs' `run_task` and `act` are refused as busy.

### A click checked before it goes out (capability `element.point`)

A click whose picture is older than 1.5 s, or older than the answer to a
question, is checked again first. When its point is on a control of the sent
table, the brain names that control in the line's `element`; the client reads
the controls again and clicks only while the same control (role and names) is
still under the point. Otherwise the brain compares the pictures round the
point, and does not send the line when something else is there now. Either way
a click that is not sent is `stale_target`, never a click somewhere else.

### A stop the client confirms (capability `stop`)

When a job is stopped, the brain sends `computer.stop` with a `stop_id` to a
client that sent the `stop` capability. The client:

- cuts the command it is running at the next safe point. A `type` longer
  than 60 characters goes out in pieces, and the stop is looked for between
  them, so a long text is cut where it is;
- answers every command it still holds, the cut one too, with the error
  `bad_command: stopped`, and runs none of them;
- lets go of every key and button the agent holds;
- sends `computer.stopped` with the same `stop_id`, the `cmd_ids` it
  dropped and what it `released`. It answers also when it held nothing.

The brain cancels the job before it sends the stop, so no command of that
job follows it. It hands the client no new command until `computer.stopped`
for the last `stop_id` has come. If 2 seconds pass without it, the stop is
pending: the brain sends `error` with code `stop_pending` once, never says
that the job stopped, and hands over nothing new until the answer comes.
An answer to an older `stop_id` confirms nothing. Stopping is not undoing:
what the stopped job already did stays done.
