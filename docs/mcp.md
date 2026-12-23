# FigCraft MCP server

FigCraft ships a [Model Context Protocol](https://modelcontextprotocol.io) server so AI agents can
design with it: create and edit layers, run any menu command, inspect the result as JSON and look at
it as a PNG. It speaks newline-delimited JSON-RPC 2.0 over stdio (MCP protocol `2025-06-18`;
`2025-03-26` and `2024-11-05` clients are accepted too).

Incoming lines are limited to **32 MiB before the newline**, including whitespace. The limit is
enforced while reading: an oversized or unterminated frame stops at the first excess byte, returns
JSON-RPC error `-32600` (`message too large`, null id), and closes the stdio session without reading
the rest or dispatching later requests. Lines within the limit keep the same JSON-RPC behavior.

The server lives in `crates/mcp` (`figcraft-mcp`) and is started by the CLI:

| Command | Backend |
|---|---|
| `figcraft-cli mcp` | **The open app, through the ArtCraft Launcher**: while the launcher's *Settings › AI agents › Let AI agents use Craft apps* names FigCraft, each call goes to the open FigCraft window; while FigCraft is closed, *When FigCraft is closed* in Preferences decides (start it, headless, or an error). Without the switch: headless. |
| `figcraft-cli mcp --when-closed launch\|headless\|error` | The same, with this choice instead of the one in Preferences while FigCraft is closed. |
| `figcraft-cli mcp --headless` | **Headless**: an in-process engine session with one untitled document. No window; renders with the CPU renderer. |
| `figcraft-cli mcp --attach <port>` | **Attached** (deprecated, goes in a future release; it prints a line saying so): drives a running FigCraft app through its control channel (`figcraft --control <port>`). The user sees every change live. |

The `diagnostics` tool reports why a server is headless.

**Through the ArtCraft Launcher.** The launcher's switch is the one place a person lets agents use
the Craft apps; FigCraft has no agents switch of its own, and only the launcher writes MCP client
configurations (its one `ArtCraft` entry reaches every app). While the switch names FigCraft (with
the suite's `AI-MCP` flag on), the app serves an agents channel on loopback (any free port, or the
Control Port set in Preferences) with a token kept in an owner-only file in its settings folder, and
publishes `agent-connection.json` there; `figcraft-cli mcp` reads that file before every call and
signs in with the challenge handshake (the window proves it holds the token first, and the token
never crosses the wire), so the client's configuration holds no port and no token, and the app may
start, quit or restart while the client stays connected. Turning the switch off stops the channel,
cancels requests still waiting for the window and removes the file, with no restart; a port that is
taken is tried again every few seconds. A Nightly never listens, and neither does a window started
with `--control` (that channel is for scripts). The link, the handshake and the connection file are
the suite's (craft-libs `craft_automation::agents::AgentLink`), the same in every Craft app. The agents
channel takes requests of up to 1 MiB and answers with up to 8 MiB: put large images in a file in the
agent folder and open it rather than sending them inline.

What agents ask the window to read or write is confined to the agent folders: the folders set in
*Preferences › AI agents* (shown with the launcher's switch, as every Craft app shows it), or
`Documents/ArtCraft/Agents/FigCraft` (made when missing) for an empty one, unless the app was started
with automation roots of its own, which apply instead. Agents can't change these settings
(`pref.agents` refuses a request confined to automation roots). A call that finds no window follows
*When FigCraft is closed*: start FigCraft and wait for it (the default), a session without a window,
or an error that asks to open FigCraft. A session without a window uses the automation roots given
to the command, or else the agent folders. Without the switch, plain `mcp` runs headless and needs
both roots, as before. The `agent_folders` tool tells an agent which folders it may use.

**Saving somewhere else.** A save or an open outside those folders is refused on purpose, and the
sandbox is not changed for one agent. To let agents use another folder, add it: in the window, under
*Preferences › AI agents* (the folders agents may use); in a headless session, with another
`--automation-read-root DIR` / `--automation-write-root DIR` (each repeatable), or in an app started
with them, by restarting it with the extra flags. Every folder on the write list is writable by every
agent, so add the project folder an agent needs, not a parent such as the home folder.

Agents in the open window reach no collaboration server unless the person allows one under
*Servers agents can reach* on the same page (`pref.agents {allowedServers: [...]}`, empty by default;
agents can't change it either). Each entry is a `ws://` or `wss://` server address with no query or
key, and it lets agents join, publish, share online and reconnect on that server exactly as
`--automation-allow-server` does below, without a restart.

`--attach` (deprecated) also takes `host:port`. The control channel only listens on 127.0.0.1, and every
connection shows the app's per-launch token first: `--attach` reads it from the token file the app
wrote for that port (or `FIGCRAFT_CONTROL_TOKEN`; see [control-protocol.md](control-protocol.md)). The app takes up
to 60 s over each request; `--timeout SECONDS` (1–600) raises that for a client that sends big
batches: `figcraft-cli mcp --attach 7979 --timeout 300`. Headless has no such limit.

One environment variable tunes `figcraft-cli mcp` (it is not a command-line flag):

- `FIGCRAFT_MCP_NO_PARENT_WATCH=1`: turns off the parent watchdog. The stdio server exits when its stdin closes; as a second guard it also checks its parent process every 5 s and exits after 15 s without it (a client that died while another process still holds the pipe open). Set it for a launcher that starts the server and exits at once.

While an attached agent works, the app shows where, as it shows a person in a live session: its
avatar, in a colour of its own and named as its comments are signed ("Claude (agent)", see
Comments), joins the people row at the top of the right panel, and the canvas outlines the layers
its last edit changed, or that it last selected, with its name. Both go 8 seconds after its last
command, and only the file it works in shows them. This is display only: no undo step, nothing
saved, nothing sent to a live session's other people, and nothing changes in what the agent may
do.

An attached agent's copies stay inside FigCraft: `edit.copy` and `edit.cut` fill the app's own
clipboard, which the agent's `edit.paste` uses, but never the system clipboard, so nothing the
agent does replaces what the user copied (or reads it: the agent's paste never takes what another
app put there). The Copy as commands (`edit.copyAsText`, `edit.copyAsCss`, `edit.copyAsSvg`,
`edit.copyAsPng`, `edit.copyLink`) write only the system clipboard, so for an agent they put
nothing anywhere: read the CSS with `inspect.code` (`language: "css"`) and write SVG or PNG with
`file.exportSvg` or `file.export`. To hand layers to another app, export them or let the user
copy them in the window.

Attached calls fail with one of five typed errors (`AttachError`: `NotReachable`,
`RefusedAtConnect`, `QueueFull`, `LostReply`, `App`), turned into the message text only at the
backend boundary. A call is repeated automatically only when that cannot apply an edit twice:
`QueueFull` (the app said its request queue is full) up to 3 times, 100, 300 and 900 ms apart;
for read-only methods (`document.inspect`, `node.get`, `doc.revision`, `ui.render`, `ui.screenshot`,
`ui.inspect`, `engine.commands`, `events.poll`, `doc.list`, `doc.status`) also a fresh connection the
app closed without a byte (same backoff) and one lost reply. A lost reply of anything else is not
replayed: the app may have applied the request. The error reports that the operation may have
completed; inspect the document before retrying an edit. The next explicit call reconnects.
If that connection cannot be established, the error says the request was not sent.
A reply from the app is read up to **512 MiB before the newline** (the largest window capture is
256 MiB as base64). The backend stops reading a longer reply at the first byte past the limit and
treats it like a lost reply: the connection is closed, the operation may have completed, and the
next call reconnects. For larger exports, give `export` a `path` or lower the scale.
A connection the app closed while it sat idle is noticed before the next request is written and
replaced then, so a pause between calls is not an error.

The app keeps answering while its window is minimised or covered by other windows (see
`docs/control-protocol.md`): edits, inspection (`inspect_ui` too), pointer, key and text input and
renders work as usual (minimised, each request to the app takes up to about 0.1 s; under Wayland,
which can't report a minimised window, about half a second). Only a capture
of the window itself (`screenshot` with `window`) needs it on screen: it is then an error at once;
`screenshot` without `window` renders the document instead.

### A file open in a window and in a headless session

A headless session (`--headless`, or a call made with no window) edits its own copy of the file in
memory: the window sees nothing until the agent calls `save_file`. The open window notices that save
by itself and reloads the tab in place (`file.refresh`, see [Control protocol](control-protocol.md)),
keeping the tab, its view and the selection that still exists. Close and reopen are not needed. A
tab with unsaved changes of its own is not reloaded, and auto-save never overwrites the newer file:
the tab shows a **Changed on disk** banner with *Reload* (`file.revert`; it first asks "Discard your
unsaved changes?" with *Cancel* and *Discard and reload*) and *Keep mine as a copy* (saves as
`<name> copy.figcraft`, then `copy 2`, …, replacing nothing). When auto-save finds this on a tab that
isn't shown, a toast says so once. A save still being
written, or one the app can't read, leaves the tab as it was and is tried again later. Through the
ArtCraft Launcher, with the window open, the agent edits the window's own document and every change
shows at once, with no save needed.

### Confining file access

The roots below belong to the **headless** side: the session `figcraft-cli mcp` runs itself, with
no window. A server attached with `--attach` runs the commands inside the app instead, so the app
confines them — from the flags it was started with, not from anything passed to the CLI.

```sh
figcraft-cli mcp --automation-read-root /work/project --automation-write-root /work/project/out
```

```json
{"mcpServers": {"figcraft": {"command": "/path/to/figcraft-cli",
  "args": ["mcp", "--automation-read-root", "/work/project", "--automation-write-root", "/work/project/out"]}}}
```

The two flags (the other Craft apps take the same ones) keep an agent to the folders you give it.
Each may be given more than once, as `--flag DIR` or `--flag=DIR`:

- Every file a tool call reads must lie inside a **read root or a write root**; every file it writes
  inside a **write root**. Anything else is refused with an ordinary tool error the agent can read
  and correct, for example `automation path rejected: /etc/x.png is outside the folders that may be
  written: /work/project/out. The person sets the agent folders in Preferences > AI agents`. Nothing
  is written and the server keeps serving.
- **An open file outside the folders** may be read again, and only that very file, while its tab has
  no unsaved changes: `open_file {path, reload: true}` or `file.revert`. No dialog is shown.
- **A closed document:** `no open document …` says who closed it and adds `; its file was <path>`.
  An agent is told the path only when it is confined to folders and the file is inside them.
- Read and write authority are separate. With only `--automation-read-root` nothing can be written
  to disk (`export` and the export commands without a `path` still return the bytes). Without the
  ArtCraft Launcher's switch, or with `--headless`, headless MCP refuses to start unless both
  `--automation-read-root` and `--automation-write-root` are supplied; with the switch on, a session
  given no roots uses the agent folder.
  Attached MCP takes neither flag; the attached app's roots govern its file access.
- The roots must be existing folders: a missing one, or a file, stops the server at startup.
  `initialize`'s `instructions` name the folders, so the agent knows where it may work.
- **What is covered:** everything a call does, because the engine reaches the file system through
  one module (`crates/engine/src/automation/file_access.rs`), and `crates/engine/clippy.toml` refuses `std::fs`
  anywhere else in the engine, so a command added later is covered too. That is `open_file` (and the
  `variables` file it may name), `save_file`, `export {path}`, and through `run_command` / `batch`
  every command that names a file: `file.open`, `file.openRecent` (recent files outside the roots
  are never listed, opened, removed or named: `index` counts the files listed), `file.import`,
  `file.placeImage`, `image.place`, `file.save`, `file.saveAs`, `file.revert`, `file.recover`,
  `file.export`, `file.exportSvg`, `file.exportLayers` (and the folders it makes), `file.exportFramesPdf`, `file.exportPrototypeHtml`, the images and variables JSON read next to an imported REST API
  file, `library.add` and the library files open documents link to, `variable.import` /
  `variable.export`, `codeConnect.import` / `codeConnect.export`, `component.playground {path}`,
  `plugin.import {path}`, a development plugin's module read again from disk,
  `plugin.directory.publish {path}` and its assets, `collab.recoverFile {path}`, and the headless
  `ui.render` / `ui.screenshot` with a `path`.
- **How paths are resolved:** a relative path is made absolute against the working directory of
  the process that runs the command (the attached app's, not the server's, when attached; a
  refusal says what the path was taken as), then its links are followed: the real path is what is compared and what is opened. For
  a file that doesn't exist yet, its nearest existing folder is resolved and the rest must be plain
  names, so `..` below a folder that doesn't exist is refused, and so is a link that leads nowhere
  (writing through it would create its target, wherever that is). A path outside the roots gets
  the same refusal whatever exists there, so a refusal doesn't tell what is outside. Folders are
  compared by whole names: `/work2/x` is not inside `/work`. On Windows the case comes from the disk (`C:\WORK\x` is
  inside `C:\work`), `\\?\C:\…` paths are resolved like drive-letter ones, and
  new names that are devices (`CON`, `NUL`, `COM1`…) or streams (`a.png:x`) are refused.
  A path on another computer (`\\server\share\…`, `\\?\UNC\…`, WebDAV's `\\host@SSL\share\…`) or a device
  path (`\\.\pipe\…`, `\\?\GLOBALROOT\…`) is refused by its spelling before anything looks it up, since looking
  it up would contact that host, unless a root is on the same share; a link whose target is one of those is
  refused too. A local volume's `\\?\Volume{…}\` path is let through. A link whose text is a native NT name
  (`\Device\…`, `\??\…`, `\GLOBAL??\…`) is refused as a device path, and so is a name that ends in a period or a space, in a
  path or as a link's target, since Windows trims it where it looks a name up.
- **The network:** confined calls cannot reach a FigCraft or plugin server, except for
  `collab.join`, `collab.publish` and `collab.share` to a server explicitly allowed with
  `--automation-allow-server` (below), and `collab.reconnect` of a session on such a server. Hosting a file (`collab.host`, `collab.share {via: "local"}`), team
  libraries on a server (`library.check` refuses, and `library.updates` / `library.list` report the
  refusal for each instead of the last version fetched), plugin directories and plugins' web requests remain refused with
  `automation roots are set: commands don't reach the network …`. The app started with the flags
  confines its own window too, so its sharing is off as well, except on the servers its own
  `--automation-allow-server` flags name. One exception: a root on a network
  share (a UNC path such as `\\server\share\…`, or a mounted network drive) is still a root, so
  reading and writing inside it reaches that file server, and saving there sends the document to
  it. Give only roots you would let the agent's files go to.
- **Joining and publishing on one approved server:** add one or more
  `--automation-allow-server wss://figcraft.example.com/` flags. Each URL must be a `ws://` or
  `wss://` server address with no query or key. A join link, or the server address of
  `collab.publish {server}` and `collab.share {via: "online", server?}`, is accepted only when its
  parsed scheme, host and port match an allowed server and its path is within that server's path
  prefix. These are the only newly permitted network operations. A server that takes files only
  with its key gets it in the publish address (`wss://figcraft.example.com/?key=…`) or in `key`,
  never in the allowlist. Hosting on this computer or the local network, team libraries and plugin
  directories remain blocked. Without this flag the network remains blocked, as before.

  A confined session publishes the document it has open, which it can only have opened from inside
  its read roots: `open_file`, then `collab.publish {server: "wss://figcraft.example.com/?key=…"}`,
  and `collab.peers` has the new file's edit and view links once the upload is done.

  It also lets an agent join a file that was published once from the desktop app, or on the
  server's machine with `figcraft-server files add design.figcraft` ([server.md](server.md)). Give headless MCP
  the file's **edit link**, then call `collab.join` with it. The server-hosted document is the shared
  source of truth: the agent's edits sync to the server and other clients in the live session, and
  the server keeps confirmed edits after everyone disconnects. A later headless MCP process can
  join again with the same link. The desktop app does not need to stay open on the publishing
  machine. A local `.figcraft` file is not automatically kept in sync; use `file.saveAs` to save a
  separate local snapshot inside a write root when needed.

  For example:

  ```sh
  figcraft-cli mcp --automation-read-root /work/designs --automation-write-root /work/designs \
    --automation-allow-server wss://figcraft.example.com/
  ```

  The edit link is a file-specific secret; give it only to the agent and clients you trust. Use an
  edit link, not a view link, when the agent must change the file.

  The desktop app takes the same flag, for one window an agent drives through `--control` and a
  person also publishes from or joins live sessions in: `figcraft --control 7979
  --automation-read-root DIR --automation-write-root DIR --automation-allow-server
  wss://figcraft.example.com/` lets the window, its control channel and `figcraft-cli mcp --attach`
  reach that server, with the same matching rules. The app refuses to start when an allowed server
  isn't a `ws://` or `wss://` address without a query, or when it is given without a root.
- Not confined: the app's own folders, which no tool names (preferences, Data Recovery copies,
  plugins installed from a plugin directory, the system fonts).
- `--attach` with either flag is a usage error: the app runs the commands, so only the app can
  confine them. Start it with the same flags, `figcraft --control 7979 --automation-read-root DIR
  --automation-write-root DIR` (see [Control protocol](control-protocol.md#confining-file-access)),
  then attach as usual. The attached `screenshot` gets its PNGs from the app as data, so no
  temporary file is written anywhere.
- A path is checked, then opened: another program that swaps a folder for a link in between can
  still win that race. The roots keep an agent to the files it was given, not other software on the
  computer; if that matters, run the server as a user that can't change the roots' folders.

### Fonts

The headless server lays text out with the same fonts as the app: the fonts built into FigCraft
plus the installed system fonts, indexed once, the first time text is laid out (a session that
never touches text never pays for it). So text sizes, auto layout and exports match what users see
in the app. For renders that come out the same on every machine (CI), start it with
`figcraft-cli mcp --no-system-fonts` or set `FIGCRAFT_NO_SYSTEM_FONTS=1`: text then uses only the
built-in fonts. Attached, the app's own fonts apply. The browser build has no system fonts.

## Configure a client

Build the CLI first (`cargo build --release -p figcraft-cli`) and use the absolute path to
`target/release/figcraft-cli`.

The Linux AppImage bundles the CLI: `FigCraft.AppImage cli <args>` runs `figcraft-cli <args>`, so
`/path/to/FigCraft.AppImage cli mcp` works wherever `/path/to/figcraft-cli mcp` appears below.

### Claude Code

```sh
# headless (or, with the ArtCraft Launcher's agents switch on, the open app)
claude mcp add figcraft -- /path/to/figcraft-cli mcp --automation-read-root DIR --automation-write-root DIR
# drive the running app (start it with: figcraft --control 7979); deprecated: plain `mcp` with the
# launcher's switch on finds the open window
claude mcp add figcraft-app -- /path/to/figcraft-cli mcp --attach 7979
```

Or in a project's `.mcp.json`:

```json
{
  "mcpServers": {
    "figcraft": { "command": "/path/to/figcraft-cli", "args": ["mcp", "--automation-read-root", "/work/project", "--automation-write-root", "/work/project/out"] }
  }
}
```

### Claude Desktop

`claude_desktop_config.json` (Settings > Developer > Edit Config):

```json
{
  "mcpServers": {
    "figcraft": { "command": "/path/to/figcraft-cli", "args": ["mcp", "--automation-read-root", "/work/project", "--automation-write-root", "/work/project/out"] },
    "figcraft-app": { "command": "/path/to/figcraft-cli", "args": ["mcp", "--attach", "7979"] }
  }
}
```

### Tool profiles

`figcraft-cli mcp --profile core|full` (or the environment variable `FIGCRAFT_MCP_PROFILE`; the flag wins; default `full`) picks how many tools `tools/list` shows. `full` lists every tool with its full description. `core` is for agents with little context: 21 tools (`list_commands`, `run_command`, `batch`, `create_node`, `set_properties`, `get_node`, `find_nodes`, `get_nodes`, `inspect_document`, `summarize_document`, `select`, `screenshot`, `export`, `undo`, `redo`, `diagnostics`, `use_document`, `open_file`, `save_file`, `checkpoint`, `restore_version`) plus `more_tools`. Their descriptions shrink to the first sentence plus the key arguments (`Args: command, params?, ...`), and each argument's description to its first sentence.

The other tools are hidden. Calling one by name fails with a tool error that says it is hidden and how to enable it. Their engine commands still run through `run_command` (find them with `list_commands`), and `more_tools` lists the hidden tools, one line each. `tools/list` carries the profile in `_meta` (`{profile, note}`) and the server instructions mention it. An unknown profile value (flag or variable) stops the server at start.

On Windows, write the paths with doubled backslashes (`"C:\\Users\\me\\FigCraft\\figcraft-cli.exe"`)
or forward slashes. A configuration from before 0.19 that passes only `["mcp"]` now stops at start
(Claude Desktop says it failed to connect, and its log for the server reads `headless mcp requires
both --automation-read-root and --automation-write-root`): add both roots, as above, or turn on the
ArtCraft Launcher's agents switch for FigCraft.

## Conventions agents must know

- Coordinates are **page units** (1 unit = 1 px at 100% zoom), x right, **y down**.
- A layer id is its number (`12`), the `0:12` form, or the layer's link as Copy link to selection
  (Cmd/Ctrl+L, also in the layer's right-click menu under Copy as) copies it: `figcraft://node/12`.
  A user can paste that link into a prompt and it works as any tool's `id`/`ids`, and as the
  layer's resource (#2295). It names the layer in the file in front (or the `document` given).
  It works the other way too: an id or link a tool returned, typed or pasted into the Actions
  palette (Cmd/Ctrl+K), offers that layer first, and Enter selects it (opening its page) and
  zooms to it; a page's id opens the page (#3628).
- `create_node` and `set_properties` take `x`/`y` **relative to the parent frame** (the page when
  there is none, so they are page coordinates then). Groups and boolean groups have no coordinate
  space of their own: a layer in a group is placed in the frame (or on the page) the group is in.
  `rotation` is the layer's angle to its parent (Figma's plugin API `rotation` is the same); `absoluteRotation` sets its rotation on the page, what the Design panel's field shows; a call takes one of the two.
  `inspect_document` reports `x`/`y` the same way, plus `absoluteBounds` in page coordinates.
  In `props`, `fill` and `stroke` also accept `"none"` (either case) or `null` as no paint, the
  same as an empty `fills`/`strokes` list, so an outline-only shape can be made in one call.
  `wordBreak` (`normal` | `keepAll`, also on `text.wordBreak`; `keep-all` accepted as input,
  output always `keepAll`) wraps Korean word by word instead of between syllables; a word wider
  than the box still breaks. Chinese and Japanese text in the same layer keeps breaking between
  its characters, so HTML/CSS code export writes `word-break: keep-all` only for layers without
  it (CSS would hold those runs whole too).
- Frames, groups, sections and masks: drawing a frame or section with the `pointer` tool around
  layers puts those fully inside it in it; sections go only on the page or in sections (moves,
  drags, pastes and new sections elsewhere are refused or land on the page); resizing a section
  leaves its contents where they are, and so does resizing a frame with `cmd` held (constraints
  ignored); a layer a mask hides can't be clicked there, and a mask group's box and exports are
  the mask's (plus any layers under the mask).
- Repeated UI (buttons, inputs, cards, list rows, tab bars, icons) is a component and its copies
  are instances: make it once with `component.create` (or `create_node` type `component`) and place
  each other copy with `instance.create {component, parent?, x?, y?}` rather than duplicating the
  layers, so every copy follows the main. States and sizes are variants of one set: name the mains
  `Property=value` (`State=Default`, `State=Hover`) and run `component.combineVariants` on them;
  `component.addVariant {id}` adds one more. What changes per copy is a component property:
  `component.addProperty {id, name, type: text|boolean|instanceSwap, layer}` on the component, or
  on the set once its variants are combined, then `component.bindProperty {layer, property}` for
  each other variant's layer (a property added to one variant before combining stays that
  variant's, so an instance switched to another variant loses it); `instance.setProperties {ids,
  properties}` sets it on each copy. The server's `initialize` instructions say this too, since
  agents otherwise tend to copy layers.
- Children of an auto-layout frame are positioned by the layout: set `layout`, `gap`, `padding`,
  `mainAlign`, `crossAlign`, `sizingH`/`sizingV` instead of x/y. In one call, `layout` applies
  before the keys that tune it, so `{"layout": {"mode": "vertical"}, "gap": 8}` keeps the gap;
  auto layout keys beside a `layout` of `null` or `"none"` are refused. More auto layout props:
  - `sizingH` / `sizingV`: `fixed`, `hug` (auto layout frames and text) or `fill` (children in an
    auto layout flow). A child can't fill the axis its parent hugs along the flow: setting `fill`
    turns the parent `fixed` on that axis (the session notice reads "Width set to Fixed for <name>"),
    and a parent set to `hug` turns the children that filled it `fixed`. Across the flow the parent keeps
    hugging and the child takes the line's cross size (the largest sibling that doesn't fill, its min
    counted, padding outside); the parent turns `fixed` ("Height set to Fixed for <name>") only when no
    such sibling is left, and `fill` across a wrapping row that hugs that axis is refused. `node.set`
    lists each layer it turned `fixed` this way in `warnings` (such as `2 “Root” (frame): sizingV Hug → Fixed,
    because a layer in it now fills it`), and names a variant it leaves reaching past its
    component set when the set clips and has no auto layout (the set keeps its size, so the part
    outside is hidden; `layout.add` on the set makes it grow with its variants). A
    layer moved out of auto layout (or whose frame loses it) keeps its size as `fixed`. Fill
    children share the space like CSS flexbox, within their min/max.
  - `minWidth` / `maxWidth` / `minHeight` / `maxHeight` (px, `null` removes) bound Hug, Fill and
    Fixed sizes; a hugging text wider than its max width wraps.
  - `absolute: true` takes a child out of the flow (it stays where it is and follows its
    `constraints` when the frame resizes; Fill becomes Fixed).
  - `mainAlign` takes `min`, `center`, `max` or an auto gap: `spaceBetween` (no space at the
    edges), `spaceEvenly` (the same space in every gap and at the edges) or `spaceAround` (gaps
    twice the edge space). An auto gap never goes below 0.
  - `padding` never lets a frame get smaller than it: a fixed or hugging frame (or one with a
    smaller max size) sizes up to its padding.
  - `strokesIncluded` (default `true` for new auto layout): the frame's own inside stroke takes up
    space like padding (per side with `strokeSides`); center and outside strokes never do.
  - `reverseZ` (canvas stacking): `true` paints and hits the first child on top, `false` (default)
    the last. The layer order doesn't change.
  - `crossAlign: "baseline"` lines up the first text baselines in horizontal layouts (other layers
    align to the top; nested auto layout frames use their first child's baseline).
  - `wrap` with `crossGap` (alias `rowGap`) for the gap between wrapped rows (horizontal) or
    columns (vertical layouts wrap top to bottom into new columns).
  - `object.convertToGroup` / `object.convertToFrame` turn a frame into a group or back in place
    (layers stay put; a group has no auto layout, fill, stroke, corner radius, clipping or grids).
  - `object.convertToSection` turns a frame on the page or in a section into a section in place, and
    `object.convertToFrame` turns a section back into a frame (keeping its fill, not clipping).
  - `contentAlign` (wrapping layouts): `auto` (default) packs the lines `crossGap` apart at the
    start, centre or end `crossAlign` names (lines of nothing but fill children stretch instead);
    `spaceBetween` puts the free space between the lines (one line, or no free space: like `auto`).
  - Grid (`layout: "grid"`): `gridColumns`, `gridRows` (minimum; rows grow), `columnGap` /
    `rowGap`, track sizes `columnTracks` / `rowTracks` as `[120, "1fr", "auto"]` (px fixed, `fr`
    fill share, `auto` hug) or the `layout.setTrack {axis, index, sizing, value?}` command; on a
    child, `gridColumn` / `gridRow` (0-based anchor cell, `null` = placed automatically) and
    `gridColumnSpan` / `gridRowSpan`, and `gridAlignH` / `gridAlignV` (`min`, `center`, `max`;
    `auto` or `null` uses the frame's alignment) to align it in its cell. `fr` tracks behave like
    the CSS `fr` unit: a track never gets less than its content (a fixed-size child bigger than
    its share keeps it; the other `fr` tracks share the rest). `inspect` reports a grid child's
    resolved `gridCell`.
  - Tidy sweep (one undo step; a second run changes nothing; instance contents are skipped):
    `layout.fixSweep {ids?}` rounds the gap, the gap between lines and the padding of the auto
    layout frames in the layers (and inside them) to whole pixels, unless a variable sets them,
    then runs `layout.detachAbsolutes {ids?}`, which takes visible absolute layers back into the
    flow when the flow would leave them where they are (within half a pixel). Both return
    `{rounded, detached}` (the frame and layer ids they changed).
- `edit.duplicate {ids?, index?, dx?, dy?}` returns `{ids, idMap}`: `idMap` maps every duplicated
  layer and descendant (old id to new id). In an auto layout, repeated duplicates of the same source
  line up after the previous copy; `index` puts the first copy at that position in the parent.
  `instance.place {component, x, y, parent?}` puts the instance in `parent` instead of the frame
  under the point. `node.set` warns when `width`/`height` is held back by a `minWidth`/`maxWidth`.
  `rotation` is degrees, positive counter-clockwise on screen.
- Layer order: `node.reparent {ids?, parent, index?, keepRelative?}` moves layers into `parent` (keeping their place
  on the canvas, or with `keepRelative: true` their x/y/rotation relative to the new parent, or taking their place in its auto layout flow) and `node.reorder {id, index}` moves
  one within its parent. `index` counts the parent's children bottom first (in auto layout, the
  first in the flow) and is where the (first) moved layer ends up after the move, in the same parent
  or a new one; several layers land together in their stacking order. No `index`, or one past the
  end, puts them on top (last in the flow).
- **Upsert by key:** `node.upsert {key, type, parent?, replaceChildren?, x?, y?, width?, height?,
  index?, name?, absolute?, text?|characters?, path?|points?, closed?, props?, children?, select?}`.
  A key no layer has makes the layer like `node.create` → `{id, created: true, children?}`. A key a
  layer has updates it, keeping id, position and comments → `{id, created: false, deletedCount,
  children?}`; `parent` and `index` are then ignored, and `points` and `closed` are refused (give
  `path`). Children stay unless `replaceChildren: true`, which deletes them and makes `children`.
  A different `type` is an error. One undo step.
- **Visible padding:** `measure.ink {ids?, tolerance?}` (default 1; `where` works too) →
  `{results: [{id, left, right, top, bottom, unequal}]}`, the gap from each edge of the frame to what
  is drawn inside it, read from rendered pixels without the frame's own fill, stroke and effects.
  `unequal`: left/right or top/bottom differ by more than `tolerance`. Nothing drawn: `{id, empty: true}`.
- **`viewBox` for paths:** `node.create` (a vector with `path`) and `vector.create` take
  `viewBox: [x, y, width, height]`. `x`/`y` are then the box's top left, the path keeps its place
  inside it, and `width`/`height` scale the box; stroke width is not scaled.
- **Excluding names:** `nameNot` in `find_nodes` / `node.find` / `where` leaves out layers whose name
  matches a `nameGlob` pattern, or `{regex}` as `nameRegex` takes it (no look-around).
- **Every menu action is a command** (`list_commands`), and most commands act on `ids` when given,
  else on the selection. New layers become the selection.
- Colours are `"#RRGGBB"` or `"#RRGGBBAA"`. Inside fills and strokes, `color` may also be a hex
  string and gradients can be written `{"type": "linearGradient", "stops": ["#7048E8", "#1098AD"]}`;
  the engine reads them as its paint JSON, so `run_command`, `figcraft-cli run` and the control
  channel take them too. Effects passed through the MCP tools may use hex `color` strings as well.
- **Blend modes**: `blend` on a layer (`node.set`) or a paint (`fill.set` / `stroke.set`) is a
  menu label or CSS keyword (`"Normal"`, `"pass through"`, `"multiply"`, `"plusDarker"`, ...;
  `normal` is Normal). Groups and frames start as pass-through: their children blend with what is
  behind them, through clipping too (SVG exports put a clipping frame's clip on what it holds, since
  a clipped group would isolate it); Normal blends the children among themselves first (SVG
  `isolation:isolate`, a PDF isolated group). Plus darker is exact in renders and pixel exports;
  PDF has no such mode (multiply) and SVG writes the CSS `plus-darker` keyword. Inspecting a layer
  reports a paint's `blend` when it isn't normal.
- **Drop shadows** hide behind what their layer covers, its fills (translucent and 0% ones too)
  and strokes, unless the effect has `showBehind: true`; groups, and layers whose pixels a layer
  blur or texture moves, hide them behind their pixels instead. SVG exports cut them out the same
  way, with filter regions as large as the effects reach.
- **Colour profile**: colour values are in the file's profile, sRGB (default) or Display P3
  (`inspect_document` reports `colorProfile`). `file.colorProfile {profile: srgb|displayP3,
  convert?}` changes it: `convert` (default true) converts every colour value so colours keep their
  appearance (a colour calculation's mix keeps its ends exact; its colours in between move
  slightly); `false` keeps the values and reinterprets them. Images are converted from their own colour
  profile into the file's space: an embedded ICC profile (PNG, JPG, WebP, TIFF; RGB or grey), a PNG's
  `sRGB` / `gAMA` / `cHRM` chunks, else sRGB (also for CMYK or damaged profiles); `image.place` reports
  the profile's name as `imageProfile` (`null`: none usable, taken as sRGB). PNG exports are tagged (`sRGB` chunk, or a Display P3 ICC profile plus
  `cICP`), JPG embeds the ICC profile for sRGB and for Display P3, WebP embeds it for Display P3 only (sRGB WebP is untagged), and SVG and RGB PDF export Display P3 files
  converted to sRGB (out-of-gamut colours clip). PDF with `cmyk` converts them to sRGB the same way and then to DeviceCMYK. The app's canvas shows sRGB (P3 colours outside sRGB clip on screen):
  `view.proofSrgb {on?}` (View ▸ Soft-proof sRGB) stripes those pixels so `screenshot {window:
  true}` shows where they are (after the next canvas render), and the colour picker says Outside
  sRGB for such a colour.
- **Image adjustments**: image paints carry `filters` (exposure, contrast, saturation, temperature,
  tint, highlights, shadows; each -1..1). `image.adjust {ids?, target?: fill|stroke, index?,
  preset?, filters?}` applies a built-in preset (`vivid`, `muted`, `warm`, `cool`, `blackAndWhite`,
  `fade`, `reset`) or one saved in the file, with any `filters` values on top.
  `image.replace {ids?, target?: fill|stroke, index?, data | path}` puts another image in a paint
  (by default each layer's top image paint), keeping its fill mode, crop, position and adjustments;
  a paint at `index` that isn't an image becomes one, filling the layer.
  `image.data {image | ids?, target?, index?}` reads an image the file holds, by its key (a paint's
  `image`) or a layer's paint, as `{image, format, width, height, bytes, data}`: `data` is base64 of
  the original file, never re-encoded. Plugins with read access may call it.
  `image.savePreset {name, filters?}` saves the current (or given) adjustments in the file,
  `image.deletePreset {name}` removes one and `image.presets` lists both kinds.
  `image.crop {ids?, index?}` (one layer) switches its top visible image fill (or fill `index`) to
  Crop, keeping the picture where it was, and returns `{id, index}`; the app also enters crop mode
  on the canvas. The crop itself is the paint's `crop` transform (`fill.set`).
  `image.vectorize {ids?, colors? (1–32, default 8), detail? (0–1, default 0.5), keepOriginal?}`
  traces each layer's visible image fills, as they draw in its box, into a group of filled vector
  layers in its place, one per colour, the largest area at the bottom and each reaching under the
  ones above it; transparent areas get none, and colours of under half a percent of the pixels (the
  blend along an edge) go to the nearest one kept. `detail` traces more pixels, keeps smaller
  specks and holds outlines closer to them. The layer is replaced, or hidden under the result with
  `keepOriginal`; one undo step. Returns `{ids}` (the groups), which become the selection.
  `image.editInPhotoCraft {ids? (one layer), index?, path?}` (Edit in PhotoCraft) writes the
  layer's top image fill (or fill `index`) as its original file to `path` (default a new file in
  a `FigCraft image edits` folder only this user can reach: the temporary folder, or on Linux and the BSDs the runtime folder (`XDG_RUNTIME_DIR`) or `~/.cache`, which the write root must allow) and links the file to that fill;
  it returns `{path, image, format}`. Linking the same fill again reopens its file. The desktop app opens the file in PhotoCraft; over MCP the
  agent edits the file itself. `image.syncEdits` then puts every linked file saved since into its
  fill, one undo step, keeping the fill's mode, crop and adjustments, and returns
  `{updated: [{id, path}], errors}`. A missing file keeps its link until it is saved again; a
  removed fill unlinks its file; fills have no identity, so when another fill of the layer shows the
  image and the layer's fills changed since, no fill is guessed: the save waits until its fill can be
  told apart again (an undo that brings the fills back puts it in) or is linked again. Linking without a
  different `path` reopens the file when it is the layer's only link of that image that lost its
  fill; with several, none is guessed: the fill gets a new file and the waiting saves stay in theirs.
  A different `path` links the fill to that file instead, and the waiting save is no longer taken
  in. A file holding a save not taken in yet is never written over: such a `path` is refused. A file written by a batch that fails is not
  taken in as a save. A file that can't be decoded yet is read again at its next save. The desktop app runs it when it notices the save.
- Text props (`fontFamily`, `fontStyle`, `fontSize`, `lineHeight`, `letterSpacing`, `textDecoration`,
  `textCase`, `textFills`, `fontVariations`…) apply to the whole layer, or to chars `start`..`end`
  when given (`text.style {id, start, end, …}` does the same). Styled ranges come back as
  `styledRuns`. Variable fonts: `fontVariations` (alias `variationSettings`) sets axis values in
  user units, e.g. `{"wght": 550, "wdth": 85}` (`null` = back to what the style name implies);
  `text.setVariations {variations, replace?}` merges instead. `text.fonts {family, style?, axes: true}`
  lists a font's axes and named instances (named instances are also valid `fontStyle` values).
  `text.calculate {ids?}` replaces each text layer whose text is an expression (`12 * 4 + 3`,
  `spacing * 2` with variables read in the layer's modes, `"Total: " + 3 * 5`) with its value, one
  undo step; it returns `{calculated: [{id, text}], skipped: [{id, reason}]}` and is refused when
  none of the text is an expression.
  `text.missingFonts` lists the families the document names that aren't installed
  (`{families: [{family, layers, source}]}`); their text draws in a fallback font.
  `text.usedFonts` lists each family and style the text is set in (a layer or text style
  bound to font family, style or weight variables in each of their modes), with what the file recorded
  about it, as the file was when it was opened (`recorded: {postscript, version, source}`), the face here (`here`,
  null when this computer lacks that style) and how they compare (`match`: `exact` when every
  field the file recorded is the same here, `otherVersion` when one differs or can't be read here, `installed` when the file recorded nothing to compare, or `missing`). Saving
  writes a new record to the file for every font the text uses (the open document keeps the one
  it was opened with); a font this computer lacks keeps what the file had (#1025). `complete` is
  false when a layer or text style's font variables have more than 4,096 mode combinations: only
  that many are tried, so the list may be short; saving then keeps the file's other records and
  its result carries a `warnings` entry saying the font record may be incomplete. On the desktop,
  `font.download {family}` installs a family whose `source` isn't null (Google Fonts, Noto) from
  the font store, in the background: pinned, checksum-verified files into the Craft apps' shared
  font folder. It works only while the user has allowed downloading fonts, which only the user can
  do, in the app's Missing fonts window; otherwise it is refused. Call it again for its progress
  (`{state: downloading, done, total}`); once installed, the call fits the open document's text to
  the font (`{state: installed, refitted}`). `font.downloads` lists the downloads and whether
  downloading is allowed (`{allowed, downloads: [{family, state, error?}]}`), and
  `text.fonts {downloadable: true, query?}` the font store's families that aren't installed, with
  `query` in their name (the font menu's search lists them too). Fonts are indexed once
  per process: after installing one, `text.rescanFonts` picks it up (`{added: [families]}`), and
  `text.loadFont {path | data (base64)}` adds a font file without installing it (`{families}`).
  Text boxes keep the size they were measured at: both refit the open document's auto-sizing text
  in the new families (`refitted: [ids]`), and `text.refit {ids?}` does it for any text, e.g. a
  file saved while its fonts were missing.
  OpenType features: `features {"liga": false, "tnum": true}`.
  Decorations: `textDecorationStyle` (`solid`, `dotted`, `wavy`), `textDecorationThickness` and
  `textDecorationOffset` (`auto`, px, or `"10%"` of the font size; the offset runs from the baseline
  down to an underline's top edge), `textDecorationSkipInk` (underlines break around descenders) and
  `textDecorationColor` (a colour, or `auto` for the text's) are character props too.
  `textPosition` (`none`, `superscript`, `subscript`) is one as well, so `text.style` with
  `start`/`end` raises or lowers only those chars; it wins over the layer's `sups` / `subs`
  features, which move onto the chars the first time a position is set.
- **Icon libraries** (desktop): `icons.libraries` lists the openly licensed icon sets FigCraft
  can download (Phosphor Icons and Bootstrap Icons, both MIT), whether each is downloaded, and
  whether downloading them is allowed (`{allowed, libraries: [{id, name, licence, variants,
  installed, state?}]}`). `icons.download {library}` downloads one in the background: a pinned npm
  archive, checked against its size and sha256, unpacked into FigCraft's icons folder. Like
  `font.download`, it works only after the user allowed it with Download in the Icons tab, which
  no command can do. Call it again or call `icons.libraries` for progress. `icons.search {query?,
  library?, variant?, limit?}` finds icons by name (`{icons: [{library, variant, name}], total}`),
  and `icons.insert {library, name, variant?, size?, color?, strokeWeight?, parent?, x?, y?}` places
  one as a frame of vector layers and selects it (`{id}`). `x`/`y` are the top left of the icon's box,
  relative to `parent`; without them it is centred in the view, or at 0,0 in a `parent`. `size` is px
  wide (default 24), `color` defaults to black, and `strokeWeight` (0–1000 px, not scaled with `size`)
  applies to layers that have a stroke. Variants: Phosphor `regular`, `thin`, `light`, `bold`,
  `fill`, `duotone`; Bootstrap `regular`, `fill`.
- **Your own icon libraries:** `icons.addLibrary {folder, id}` copies a folder's `.svg` files into
  FigCraft's icons folder as a library (variant `regular`) → `{id, icons, skipped}`. No links; at most
  256 KB a file, 64 MB and 10000 files together. File names and `id` use lowercase letters, digits and
  `-` (`id` up to 64, not a built-in's); other files are listed in `skipped`. The same `id` replaces
  the library. `icons.removeLibrary {id}` deletes FigCraft's copy. Neither needs the download consent.
  A library added by another process shows after a restart.
- **Wrap style** (`auto`, `balance`, `pretty`) works at three levels: `wrapStyle` on `node.set`
  sets the layer (every paragraph); with `start`/`end` it sets the paragraphs those chars touch,
  and a paragraph's own style beats the layer's. `text.wrapStyle` sets the selected paragraphs while
  text is edited. `get_node` reports one `wrapStyle`, or `lineWrapStyles` per paragraph when they
  differ.
- **Lists** are per paragraph: `listStyle` (`none`, `bulleted`, `numbered`) and `indentation` (the
  nesting level, 0–8) apply to the paragraphs chars `start`..`end` touch (all of them without a
  range); `get_node` reports one `listStyle` for the layer, or `lineTypes` and `lineIndentations`
  per paragraph, plus `listStartOffsets` when a numbered list starts past 1 (from a `.fig` file;
  1 shows "2."). `text.bulletList`, `text.numberList` and `text.listStyle` act on the selected
  paragraphs while text is edited. Layer props: `listSpacing` (px between list items, in place of
  `paragraphSpacing`), `hangingList` (markers outside the box) and `hangingPunctuation`. While
  editing, `key` Tab / Shift+Tab nest an item or move it out, Enter on an empty item and Backspace
  at an item's start step out of the list, and typing `- `, `* ` or `1. ` at a paragraph's start
  starts one.
- **Text styles** link chars, not just layers: `style.apply {style, ids?, start?, end?}` with a text
  style links chars `start`..`end` (while text is edited, the selected chars; else whole layers), and
  `style.detach {which: "text", start?, end?}` unlinks them (values stay). A layer's `styles.text` is
  the style all its chars share (none when they differ); `get_node` lists the linked chars as
  `textStyleRanges` (`[start, end, style id]`). Editing linked chars keeps them linked: what they set
  unlike their style is a local change (`textStyleChanges` on `get_node`: field names such as
  `fontStyle`, `decoration`), a `style.update` moves the rest, and `style.apply` again resets them.
  A text style also carries paragraph spacing and indent, the list style, the wrap style and the
  OpenType features (`paragraph` beside `style` in `style.list`; a `value` takes `wrapStyle`):
  applying it sets them (on a range, the list and wrap style go to the paragraphs touched; the rest
  is the layer's), `style.update` moves them too, and a `.fig` file keeps them with the style
  (not the wrap style yet).
  Changing what a text style sets (font, size, line height, letter spacing, decoration, case, axis
  values; at the paragraph level the spacing, indent, list and features) on linked chars unlinks
  them; `style.update` moves every linked char. `style.create {type: "text", name}` takes the
  selected chars while editing; a `value` may use the `node.set` spellings (`{"fontSize": 32,
  "lineHeight": "120%", "letterSpacing": "2%", "paragraphSpacing": 12, "listStyle": "bulleted",
  "features": {"liga": false}}`).
- **Styles stay true to their layers**: editing a styled fill, stroke, effect or layout grid list
  (`node.set`, `fill.set`, `fill.add`, a bound variable…) unlinks that style (`styles.fill` etc. go
  `null`), so a later `style.update` doesn't overwrite the edit; `style.apply` replaces variables
  bound to what the style sets; a text style goes on text layers only. In one call, a style link
  (`fillStyle`, `textStyle`…) wins over values it sets; set a deviation in a later call, which
  unlinks it. Names are trimmed per `/` folder part. A `fill` or `stroke` can also bind a variable:
  `node.create {type: "rectangle", props: {fill: {"$var": "Theme/surface"}}}` creates and binds in
  one undo step, and `node.set` takes the same wrapper. `$var` takes an exact variable id first,
  else an unambiguous exact name or `Collection/name` (names can contain `/`); unknown or ambiguous
  names are errors. The wrapper is applied after literal values and style links, and clears that
  paint's style link even when the colour is unchanged. Only `fill` and `stroke` take variables in
  props; use `variable.bind` for other fields. `style.move {styles, before?, folder?}`
  reorders (and with `folder`, renames into it), `style.duplicate {style}` adds "<name> copy" right
  below, `style.renameFolder {folder, name}`.
- **Variables**: `variable.bind` refuses a variable of a type the field doesn't take (a colour on
  `width`); scopes only filter pickers. `variable.delete` / `variable.deleteCollection` unbind the
  layers using them (they keep their last value) and give aliases to them their values. An
  explicit edit that changes a bound field's value (`node.set`, `transform.resize`,
  `object.opacityKeys`, `text.style`, `text.set`, the text size, weight and
  tracking shortcuts, a canvas drag) detaches that field's variable; fields the edit
  left as they were stay bound.
  `variable.addMode {from}` duplicates a mode, `variable.moveMode {collection, mode, to}` reorders
  (index 0 is the default mode, which layers on Auto follow). `variable.move {variables, before?}`
  reorders variables within their collection (the order the Variables window and the pickers list),
  `variable.sort {collection, group?, descending?}` sorts them by name, numbers by value (50 before
  100), `variable.sortCollections {descending?}` sorts the file's collections the same way (their
  variables keep their order, and copies of library collections their places), and
  `variable.moveCollection {collection, before?}` puts one of them before another (by default last; copies of library collections keep their places). `variable.update {codeSyntax: {WEB?,
  iOS?, ANDROID?}}` sets code names (`""` clears); generated CSS uses the Web one, SwiftUI the iOS one and
  Compose the Android one (a variable without one keeps its value there).
- **Live previews**: `text.preview {command, params}` shows what `style.apply`,
  `library.applyStyle`, `selection.applyColorStyle`, `variable.bind`, `library.bindVariable`,
  `selection.bindColorVariable`, `text.setVariations` or `text.style` (among others) would do on the canvas without an undo
  step (in place of an earlier preview); `text.endPreview` puts the document back. Any other command
  ends the preview first, so running the command for real commits it as one undo step.
- Every mutation is one undo step (`batch` makes several one step). A failing command leaves the
  document as it was.
- Programmatic calls never open dialogs.
- Verify your work: `inspect_document` / `get_node` for numbers, `screenshot` for pixels.

To find layers without changing the selection, use `run_command` with `node.find`, for example
`{"command": "node.find", "params": {"root": 12, "type": "TEXT", "text": "hello", "limit": 20}}`.
It searches strict descendants of `root`, or the current page without one, in stored child order
(depth-first, parent before children), including hidden and locked layers and instance children.
`name`, `text` (text layers only) and `component` (instances by their main component's name) are
case-insensitive literal substrings; `type` is a canonical layer type, case-insensitive. All
filters must match. The result is `{"ids": [...], "total": N}`: at most `limit` ids (default 100,
0 to 10000), with every match counted in `total`; `limit: 0` counts only. A root on another page
works without switching pages. Unknown roots or types and invalid limits are errors. In a batch,
a later step can use `{"$step": 0, "field": "ids/0"}` to target the first match.

Further `node.find` filters, all ANDed with the above: `nameRegex` (case-insensitive regular expression, matched anywhere in the name), `nameGlob` (`*` and `?` against the whole name, case-insensitive), `fill` and `stroke` (a colour like `"#111111"`: the layer has a visible solid paint of that colour), `strokeWeight`, `width` and `height` (a number, or `{"min": 20, "max": 30}`, inclusive), `parent` (the direct parent's id) and `variant` (`{"State": "Hover"}`: a variant component, or an instance of one, whose variant properties match, case-insensitively). Example: `{"type": "VECTOR", "strokeWeight": {"min": 0, "max": 1.9}, "parent": 12}` finds the thin strokes of one icon.

Structural `node.find` filters, also ANDed (none of them select, switch pages or add history): `page` (a page id, a page name or `"all"`; searches that page instead of the current one, without opening it; `root` wins when given, and with `"all"` the ids of every page come back in page order), `widthNot` / `heightNot` (a number or a list of numbers: layers whose width / height differs from every one of them, within 0.01), `outsideParent` (`true`: layers whose box reaches more than 0.5 px past the box of their parent frame, section or component, on any side; `false`: the others; groups and boolean groups are looked through, as for `x` and `y`, and layers straight on the page are never outside), and `edgeGap` (`{"edge": "top"|"bottom"|"left"|"right", "min": 0, "max": 8}`, or a list of them that must all match: the gap between the layer's edge and the same edge of its parent frame, inclusive; the bottom gap is `parent height - (y + height)`, negative when the layer passes the edge). With `"details": true` the result also has `nodes`, in the order of `ids`: `[{"id", "name", "type", "parent", "x", "y", "width", "height"}]` (`parent` is the direct parent's id; `x` and `y` are relative to the parent frame, like `get_node`), so one call finds and describes; `ids` and `total` are unchanged. Example, the cards in one frame that sit less than 16 px from its bottom edge: `{"root": 12, "name": "Card", "edgeGap": {"edge": "bottom", "max": 16}, "details": true}`.

To find layers that are cut off or stick out, run `inspect.overflow` (`{"root"?, "page"?, "limit"?}`; the current page by default, `limit` default 200, up to 10000; read-only). It checks every visible layer against its parent frame, section or component and answers `{"items": [{"id", "name", "parent", "parentName", "kind", "detail"}], "total", "truncated"}` in stored child order. `kind` is `outside-parent-clipped` (the box passes a parent that clips content, so that part is cut), `effect-clipped` (the box fits a clipping parent but its drop shadow, layer blur or outside stroke is cut), `outside-parent` (the box passes a parent that does not clip, such as a section or a frame with clipping off) or `text-overflow` (a fixed-size text layer whose laid-out text is taller or wider than its box; auto-width and auto-height text never overflow). `detail` says by how much, in px: `"10 past left, 4 past bottom"` for the box kinds, `"text is 96 tall, the box 40"` for text. Hidden layers and their children are skipped; a group is judged by its children.

To see an auto layout frame at other widths without changing the design, run `layout.previewWidths` (`{"id", "widths": [375, 768, 1440], "heights"?, "render"?, "scale"?}`; read-only, no undo step). `widths` takes 1 to 12 numbers from 1 to 20000; `heights` (same count) sets each preview's height, else the frame's own height setting applies (a hugging height follows the content). Each width is laid out on a copy of the document with the code `node.set` uses, so the design, selection and history stay as they are. The answer is `{"id", "previews": [{"width", "height", "rows"?, "children": [{"id", "x", "y", "width", "height"}], "childCount", "overflowing": [ids]}]}`: `width` and `height` are as laid out (min and max sizes apply), `rows` is the number of rows of a wrapping frame (columns for a vertical one), `children` lists the first 200 visible layers relative to the frame, and `overflowing` the visible children whose box passes the frame by more than 0.5 px. With `"render": true` each preview also has `"format": "png"` and `"data"` (base64) rendered at `scale` (default 0.25). A 1440 wide wrapping frame with five 300 x 100 children and gap 20 previews at 375 / 768 / 1440 as 5 / 3 / 2 rows and 580 / 340 / 220 high.

To recolour in bulk, run `edit.replaceColor`: `{"command": "edit.replaceColor", "params": {"from": "#FF0000", "to": "#00AA55", "scope": "file", "tolerance": 0.02}}`. It changes every visible solid fill and stroke whose colour equals `from` (`"#RRGGBB"` or `"#RRGGBBAA"`; an alpha in `from` must match the paint's effective alpha) to `to`, keeping the paint's opacity and blend (an alpha in `to` sets the opacity). `scope` is `selection` (the selected layers, or `ids`, and everything inside them), `page` (the default) or `file` (every page); `fills` and `strokes` (both default `true`) pick which paints; `tolerance` (0 to 1, default 0: exact) is the largest per-channel distance still counted as equal. Gradients, images and paints bound to a colour variable are left alone. The result is `{"changed": [layer ids], "paints": N, "skippedBound": [ids of layers with a matching variable-bound paint]}`; the whole run is one undo step.

The SVG icon preset (`iconPreset: true` on `export` and `export_many`, with `currentColor: true` or a hex colour to turn the icon's only colour, or that colour, into `currentColor`) tidies an exported SVG for icons: per-path `matrix(...)` transforms are baked into the path data (a uniform scale also scales `stroke-width`; a non-uniform scale on a stroked path keeps its transform), groups without their own look are unwrapped and a lone child takes its group's attributes, a clip that is exactly the view box is dropped (with its definition), numbers keep at most 3 decimals, and the view box is the layers' own box (so a 24x24 icon frame gives `viewBox="0 0 24 24"`, strokes that stick out of it included). Path data stays absolute (`M L Q C Z`). Imported and drawn path vertices are rounded to a millionth, so float noise like `2.000000000000001` does not appear in readbacks and exports.

## Tools

| Tool | What it does |
|---|---|
| `list_commands {filter?, brief?, limit?, offset?}` | The commands: id, label, menu, shortcut, undoable, params doc. `brief: true` leaves the params docs out (a fraction of the size, for scanning all commands) and matches `filter` against the id, label and menu only; one command's params come from `figcraft://command/{id}` (#2534). The first 400 (`limit` up to 2000); a last line says what is shown, and `offset` reads the next page. |
| `more_tools {filter?}` | Core profile: the tools it hides, one line each (name and first sentence of the description), narrowed by `filter` (a case-insensitive substring), and how to enable them (see [Tool profiles](#tool-profiles)). In the full profile it says nothing is hidden; only the core profile lists it. |
| `run_command {command, params, continueOnError?, limit?, cursor?, documents?}` | `continueOnError`, `limit` or `cursor` run the command once for each target layer (`ids`, `where` or `list` in `params`, else the selection) as one undo step (`command.each`) and answer `{command, processed, ok, failed, remaining, done, items: [{id, ok, result \| error}], nextCursor?}`: `continueOnError: true` rolls back a layer that fails alone and goes on, false (the default) stops at the first failure and changes nothing; `limit` (default 200, up to 5000) is the layers per call, and when more remain `nextCursor` names them: call again with `cursor` set to it (and the same `command` and `params`) for the next chunk, one undo step each, until `done`. `params` may carry the generic parameters every command takes (also in each `batch` step): `where` (the `node.find` filters: act on the matching layers), `list` (act on a saved list; `list.save`, `list.get`, `list.delete` and `list.all` manage them), `dryRun` (change nothing, return `{dryRun, wouldChange, created, deleted, count, result}`) and `keepSelection` (leave the user's selection and view alone); `node.adjust {ids?, dx, dy, dw, dh, fontSize, cornerRadius, gap, padding, opacity, rotation}` changes layers by amounts and `inspect.overflow {root?, page?, limit?}` lists layers that overflow. Run any command (e.g. `align.left`, `layout.add`, `component.create`, `instance.place` (drop an instance at a page point into the frame or auto layout slot under it), `component.exposeInstance` / `instance.exposed` (nested instance properties on instances), `component.makeSlot` / `instance.slotInsert` / `instance.resetSlot` (slots, below), `inspect.code` (CSS, HTML + CSS for a whole frame, React, Leptos, Vue, SwiftUI, Jetpack Compose, ArkUI or Flutter for a layer; components take their properties as parameters and instances are calls, see Dev Mode below), `inspect.properties` (layout, auto layout, typography, fills, strokes and effects with their style and variable names; `colorFormat`: hex, rgb, css, hsl or hsb), `inspect.assets` (layers under the selection with export settings, icons and images, each with its `kind`), `inspect.code` takes `unit: rem` and `rootFontSize` for CSS, HTML, React, Leptos and Vue, `style.create`, `variable.bind`, `variable.update` (rename, describe, scope), `variable.set` with `{alias}` or a colour calculation (`{alpha}`, `{mix}`), `variable.renameMode` / `variable.removeMode`, `variable.deleteCollection`, `proto.interaction.add`, `codeConnect.set` (components linked to real code, see Dev Mode below)). |
| `batch {commands: [{command, params, as?} | {assert}], label?, onError?, continueOnError?, from?, limit?, preview?, quiet?}` | `continueOnError: true` is `onError: "continue"`. `from` and `limit` run only a window of the steps (`from` is the first step, 0-based, `limit` the most steps) and the result becomes `{results, from, processed, total, done, next?}`: call again with `from: next` to go on, each call one undo step (a `$ref` reaches only steps inside the window, and `step` numbers count from the whole batch); with `quiet` the progress stays beside `{ok, count, failures?}`. A step `{"assert": {...}}` checks the document and fails the batch when false; `preview: true` returns a diff and rolls everything back (see Assertions and preview below). A step's `params` take the generic `where`, `list`, `dryRun` and `keepSelection` too (see `run_command`). `quiet: true` returns only `{ok, count, failures?}` (failed steps of `onError: "continue"`). An empty `node.set` inside a batch is a no-op. Several commands as one undo step (`command.batch`), which keeps one copy of the document however many steps there are (an `edit.undo` step undoes the batch's edits so far together); a failing step aborts with an error like `step 2 (node.set): no such node 999 (the whole batch was rolled back: nothing changed)`; all-or-nothing for open documents and their document state. Failed inner commands are removed from the journal; preferences, clipboard, tool state and UI requests are not rolled back. A step can use what an earlier step returned: name it with `"as": "card"` and `{"$ref": "card"}` anywhere in a later step's params becomes the `id` in its result (`{"$step": n}` does the same by zero-based position); `"field"` takes another key or a slash path such as `ids/0` (see Step references below). |
| `create_node {type, x, y, width, height, parent, index, name, text, path, absolute?, props, children?, fields?, outline?, dryRun?, keepSelection?}` | `dryRun: true` creates nothing and returns `{dryRun, wouldChange, created, ...}`; `keepSelection: true` leaves the selection alone. Create a frame, rectangle, ellipse, polygon, star, line, arrow, text, vector, section, component or slice; returns `{id, node}`. Style keys may sit beside `type` (`fill`, `stroke`, `layout`, ...) and count as `props` (`props` wins on a clash). `absolute: true` puts a child of an auto-layout frame outside the flow at x/y. A frame with `props.layout` made in an auto-layout parent without `height` hugs vertically. `warnings` reports a fontFamily that isn't installed (with where to get it) or a fontStyle that draws in another face. `fields` / `outline` shrink `node` as they do for `get_node`; a bad option is an error and creates nothing. `children` makes the layers inside it in the same call and undo step: each takes the same keys but `parent`, its own `children` included, and the result's `children` mirrors the tree (`[{id, children?}, ...]`), so a batch step names any of them with a `field` path such as `children/1/id`. A refused child is named by its place (`children[1].children[0]: ...`) and nothing is made (#2185). |
| `set_properties {ids \| where, props, quiet?, fields?, outline?, documents?}` | `list` (a saved list, see `list.save`) is a third way to name the layers (`ids`, `where` or `list`, one of them); `dryRun: true` changes nothing and returns `{dryRun, wouldChange, created, deleted, count, result}` (with `matched` and `ids` for `where`/`list`); `keepSelection: true` leaves the user's selection and view alone. Instead of `ids`, `where` (the `node.find` filters, as for `select`) picks the layers: they are found first, then `node.set` changes them together as one undo step, and the result adds `matched` and `ids`. No match is an error and nothing changes; the other `where` rules are those of `select`. With `quiet` (default for more than one layer) returns only `{ok, ids, warnings?}` instead of every updated layer. `node.set` on layers (geometry, fills, strokes, effects, corner radius, auto layout, sizing, constraints, masks (`isMask`, `maskType: alpha\|vector\|luminance`), handoff status (`devStatus: none\|readyForDev\|completed`; marking again clears "Changed"), a section's `sectionContentsHidden`, text…); returns the updated layers. `warnings` reports a fontFamily that isn't installed (with where to get it) or a fontStyle that draws in another face; `fields` / `outline` shrink the layers as they do for `get_node`; a bad option is an error and sets nothing. |
| `inspect_document {depth, allPages, fields?, outline?}` | The document as JSON (its `id`, layer tree, styles, selection, history); `fields` selects layer properties, `outline: true` gives a compact tree (below). The tools that act on a document also take `document` (see Naming the document below). |
| `get_node {id, depth, fields?, outline?}` | One layer as JSON (a stroked layer reports `strokeWeight`, `strokeAlign`, `strokeJoin` and `strokeCap`, or `startCap` and `endCap` when they differ; text reports `textAlignVertical`, `textCase`, `paragraphSpacing`, `paragraphIndent`; `constrainProportions` and `overflow` when set; `node.set` also takes `strokeWidth` as an alias of `strokeWeight`); `pluginData` (`{key: value}`, values as strings) when the layer or page has layer data written with `set_properties {props: {pluginData}}`. Takes the same `fields` and `outline` options as `inspect_document`. |
| `design_context {ids?, scope?, depth?, maxNodes?, maxBytes?}` | Everything needed to build a design in one read: see [Design context](#design-context). |
| `export_assets {ids?, dir?, dryRun?}` | Write the selection's images and vectors into `dir` as files named by their content: see [Asset handoff](#asset-handoff). |
| `compare_design {image, id?, density?, tolerance?}` | Compare a capture of the built page with a frame, on this computer: see [Visual verification](#visual-verification). |
| `component_mappings {ids?, unmapped?, root?}` | Which code component each design component is: `import`, `name`, `source` (and `sourceFound` under `root`, default the server's folder), a ready `snippet`, `properties` with variants, and `values` that need translating. |
| `sync_mappings {direction, path?}` | Apply a code repository's `figcraft.connect.json` to the open design (`import`) or write the design's mappings to it (`export`); `path` defaults to that file in the server's folder. |
| `select {ids \| where}` | `list` (a saved list, see `list.save`) selects its layers like `ids`; `dryRun: true` selects nothing and reports the layers as `wouldSelect`; `keepSelection` is accepted and has no effect here (selecting replaces the selection: to act on layers without touching it, give `where`, `list` or `ids` to the tool that does the work). `where` also takes `page`, `widthNot`, `heightNot`, `outsideParent` and `edgeGap`, as `find_nodes` does. Replace the selection (`[]` deselects). Instead of `ids`, `where` takes exactly the `node.find` filters (`root`, `name`, `nameRegex`, `nameGlob`, `type`, `text`, `component`, `fill`, `stroke`, `strokeWeight`, `width`, `height`, `parent`, `variant`, `key`, `keyGlob`, `limit`): the layers are found first (engine `node.find`), then selected, and the result adds `matched` and `ids`. Nothing matching leaves the selection unchanged (`matched: 0` and a `note`). Giving both `ids` and `where`, a `where` with no filter besides `limit`, or one that matches more layers than `limit` returns (default 100, up to 10000) is an error. |
| `get_selection {}` | What the user has selected right now: `{page: {id, name}, selection: [{id, name, type, parent, x, y, width, height}], count}` (x/y relative to the parent frame; an empty selection has `count: 0`; at most 200 layers are listed, with `truncated` saying so). One `document.inspect` plus one `node.get` per selected layer, so it works headless and attached. |
| `find_nodes {name?, nameRegex?, nameGlob?, nameNot?, type?, text?, component?, fill?, stroke?, strokeWeight?, width?, height?, widthNot?, heightNot?, parent?, variant?, key?, keyGlob?, outsideParent?, edgeGap?, root?, page?, limit?, details?, documents?}` | Engine `node.find`, read-only: never selects, never changes the page, the view or the selection, so it is safe on the file the user is working in. Returns `{ids, total}` (at most `limit` ids, default 100, up to 10000; `total` counts every match). `page` is an id, a name or `"all"`; `details: true` adds `nodes: [{id, name, type, parent, x, y, width, height}]`. The filters are those of `where` plus `details`. |
| `get_nodes {ids \| where \| list, depth?, fields?, limit?, documents?}` | A cheap outline of many layers in one call, one `node.get` each: `{count, total, nodes: [{id, ...fields, childCount, children?}], truncated?}`. Exactly one of `ids`, `where` (the `node.find` filters) and `list` (a saved list) names the layers. `fields` (default `name`, `type`, `x`, `y`, `width`, `height`) are those of `get_node`; `depth` (default 1, up to 6) takes the children down that many levels with the same fields. At most `limit` layers (default and maximum 200) and what fits one message; `truncated` says how many were left out. A layer that cannot be read is `{id, error}`. |
| `contact_sheet {ids \| where \| list \| items, scale?, columns?, maxSize?}` | One PNG with many frames in a grid on a dark background, each rendered on its own at `scale` (default 0.25, 0.02-1) and numbered 1, 2, 3 ... in a box at its corner, `columns` per row (default 4); the longer side of the sheet is about `maxSize` pixels (default 2400, up to 8192): a larger grid is averaged down. Result: the image plus the legend `{frames: [{index, id, name, width, height}], columns, scale, width, height, truncated?, failed?}`. At most 64 frames (`truncated` says how many were left out); a layer that cannot be drawn is listed in `failed`. Read-only: nothing is selected and the view does not move. `items: [{document, id}]` draws layers from several open files; each legend row then has its `document`. |
| `use_document {document}` | Sets the target document: the file later calls without `document` act on (`open_file` with an attached app sets it too). `document` is an id from `doc.list`, a path or a name; `null` clears it, so calls act on the file in front. Returns `{target, documents}`. See Target document, many documents, copying and versions. |
| `copy_between_documents {from, to, ids \| where \| page, parent?, x?, y?, name?}` | `edit.copy` in the file `from`, `edit.paste` in the file `to`; neither tab nor selection changes. `ids` or `where` (run in `from`; more than 200 layers is an error) name the layers; `parent` is a layer of `to`; `x` and `y` (together) are the page coordinates of the pasted top-left. Returns `{copied, newIds, from, to}`; the originals stay. `page` (a page id of `from`, from `page.list`; not with the others) copies a whole page with `page.copy` / `page.paste`: layers, colour (and its variable when `to` has it), guides, flows, prototype settings and timeline; it becomes a new page after the one `to` shows, named `name` if given, and `to` shows it. Returns `{page, from, to}`. |
| `checkpoint {name?, description?}` | A named version of the document as it is now (engine `file.saveVersion`) to come back to with `restore_version`; does not write the file. Returns `{id, name, time}`. Takes `document`. |
| `list_versions {limit?}` | The newest `limit` (default 30, up to 100) versions, oldest first: `{total, versions: [{id, index, name, description, time, auto?, previewing?}]}` (`version.list`). Takes `document`. |
| `restore_version {id, confirm}` | `version.restore`: replaces the design with the version as one undo step. Refused unless `confirm: true`. The engine first keeps the state being replaced as an Autosave version, unless a version of it was just saved or restored. Takes `document`. |
| `compare_version {id, node?}` | What changed since version `id` (`dev.compare` with `version`): for the top-level frame or section `node`, or for every top-level frame and section of the current page (`{version, frames, changed: [dev.compare results], unchanged: [ids], failed?}`, at most 50 frames). Read-only. Takes `document`. |
| `check_changes {since, root?, page?, checks?, limit?}` | The regression check after a bulk edit (`check.changes`): runs layout lint, the accessibility audit, token audit and overflow check on the document now and on version `since` (a `checkpoint` id or index) and returns only the issues that are new: `{since, ok, new, resolved, counts: {layout, a11y, tokens, overflow}, issues: [{check, id \| ids, name?, message \| detail \| …}], truncated?, incomplete?, note?}`. An issue is the same when it is the same check on the same layer(s), so one that got worse is not new; `resolved` counts old issues that are gone; `incomplete` names checks that found over 5000 per page. `checks` limits it to some of `layout`, `a11y`, `tokens`, `overflow`; `limit` (default 50, up to 500) caps `issues`. A layer the version lacks has all its issues new. The version's checks run in a scratch session: the open file is untouched. Read-only. Takes `document`. |
| `visual_diff {since, frames?, page?, threshold?, scale?, sheet?}` | Which frames look different since version `since` (`visual.diff`): renders each top-level frame and section (or `frames`) now and in the version and lists those whose pixels changed, biggest first: `{since, compared, unchanged, changed: [{id, name, status (changed \| added \| removed), changedPercent, changedPixels, bbox: {x, y, width, height} (layer units from the frame's top-left), resized?, targeted, untargeted?}], untargeted: [ids], lastEdit: {known, layers}, sheet?, skipped?, truncated?}`. `targeted` says the last write tool call (one that carries `maxAffected`) touched the frame or a layer inside it; `untargeted: true` marks a frame that changed without that, a side effect such as a component edit reaching instances or a style or variable edit. After any other change `lastEdit.known` is false and `targeted` null. `threshold` is a percent of the frame's pixels (default 0: any pixel off by more than 2/255 counts); `scale` 0.05-2 (default 1; frames over 6 million pixels render smaller); `sheet` is a `.png` path where a contact sheet of the changed frames (up to 16, each as before, after and diff) is written, nothing when none changed; at most 50 frames per call. Read-only. Takes `document`. |
| `changesets {action: begin \| end \| list \| revert, label?, id?, limit?}` | A change journal for one task (engine `changeset.begin`, `changeset.end`, `changeset.list`, `changeset.revert`). `begin {label}` (1 to 100 characters) opens a changeset: until `end`, the file's edits belong to one named logical change and every mutating tool result's `changed` summary carries its label as `changeset`. `end` closes it: `{id, label, steps (undo steps made inside), layers, created, changed, deleted, time}`. `list {limit?}` (default 20, up to 100): `{open: {id, label, layers} \| null, total, changesets: [{id, label, steps, layers, created, changed, deleted, time, conflicts?}], truncated?}`, newest first; `conflicts` counts the changeset's layers that later edits touched too. `revert {id}` undoes that change while keeping later ones, as one undo step: layers it edited go back, layers it deleted come back at their old place, layers it created go. It is refused, naming the layers and suggesting `restore_version`, when a later change touched one of its layers (detected by layer id; revert the later change first), or when layers were made later inside one it created. Reverting a changeset whose layers are already back is a no-op (`noop: true`). Returns `{id, label, reverted, removed, restored, changed, note?, noop?}`. Layers only: styles and variables a changeset changed stay (`note` says so). One changeset is open at a time; up to 50 are kept per open file, for the session (not saved in the file). Takes `document`. |
| `find_similar {id?, minScore?, limit?}` | Layers that look like the same element as `id` on any page (`family.find`): same family tag, same component, or alike in structure, name and size. Returns `{id, family, total, twins: [{id, name, type, page, frame, score, reasons, sameFrame}]}`, best first. Read-only. Takes `document`. |
| `propagate_change {from, ids?, props?, minScore?, deep?, confirm?}` | Copies the look of `from` onto its twins (`family.propagate`): every look property that differs, never names, text, positions or sizes, unless `props` names them. Children are paired by position when the child types match. A preview unless `confirm` is true; applied, it is one undo step. Takes `document`. |
| `fill_instances {component?, rows? \| csv?, map?, mode?, ids?, keyColumn?, matchBy?, parent?, x?, y?, gap?, direction?, continueOnError?, dryRun?}` | A data merge (`instances.fill`): makes an instance of `component` for each row of JSON `rows` (objects, column → value) or `csv` text (first line names the columns; comma or tab separated, RFC 4180 quotes), or with `mode: "update"` changes the instances that exist, up to 2000 rows as one undo step. A column is read by its own name unless `map` says otherwise (`{column: property or layer name \| {layer, field?: "text" \| "visible"} \| null}`, null skips the column): a text, boolean, instance swap or variant property of the component, else a layer inside it (its text, or the visibility of a layer that is no text layer). A boolean or variant cell may be a string (`"true"`, `"Large"`), an instance swap cell the id or the name of a component; an empty cell leaves anything but text alone and clears text, a null cell leaves a value alone. Update mode finds each row's instance by `keyColumn` (the instance's layer name, or its layer key with `matchBy: "key"`) among the instances of `component` (a set: of every variant) or in `ids`, and updates all with that name; create mode names each new instance by its `keyColumn` value and stacks them down (`direction: "horizontal"` across) from `x`/`y` (default: right of the component) with `gap` (default 16) in `parent` (default the page; an auto layout parent places them itself). A row that fails (a bad value, no such layer) is put back as it was and listed while the others apply; `continueOnError: false` stops at the first failure and changes nothing. Returns `{mode, rows, created \| updated, ids (up to 500), failed: [{row, error}] (up to 100), unmatchedRows?: [{row, key}] (update rows no instance has the name of), unmatchedColumns?, truncated?}`; rows count from 0 after the CSV header. `dryRun` reports what would change. Takes `document`. |
| `swap_component {from, to, ids?, mapOverrides?, dryRun?}` | Swaps every instance of component `from` (a set: of every variant) to `to` (a set: its default variant) in one undo step (`component.swapAll`). Instances keep size, property values and layer overrides where names match, as `instance.swap` does; `mapOverrides` (`{old name: new name}`) carries overrides and property values to layers and properties the new component names differently. Instances inside other instances are left alone; `ids` limits the swap to instances that are, or are inside, those layers. Returns `{from, to, swapped, ids, skippedNested?, failed: [{id, error}], unmatched: {layers: [{name, count, id}], props: [{name, count, id}]}, truncated?}`: `unmatched.layers` are overridden layers the new component has no layer of that name for (their overrides are gone), `unmatched.props` property values it has no property for. `dryRun` lists the instances that would change. Takes `document`. |
| `replace_color {from, to?, variable?, scope?, ids?, fills?, strokes?, effects?, styles?, tolerance?, dryRun?}` | `edit.replaceColor`: every visible solid fill and stroke and every drop or inner shadow equal to `from` (`#RRGGBB` or `#RRGGBBAA`; `tolerance` 0-1 per channel) takes the colour `to`, or is bound to the colour variable `variable` (id or name). Opacity and blend stay (an alpha in `to` sets the opacity; a shadow keeps its own alpha unless `to` has one); gradients, images and paints already bound to a variable are left alone and their layers listed in `skippedBound`. `scope` is `page` (default), `file` or `selection` (`ids`, with their descendants). `styles` (default true for scope `file`, else false; not with `variable`) also recolours the colour and effect styles that hold the colour and re-applies them, so the layers using them follow and stay linked. Returns `{changed: [ids], paints, effects, styles: [style ids], skippedBound}`. `dryRun` lists the layers that would change. Takes `document`. |
| `design_system_index {kinds?, usage?, unusedOnly?, query?, limit?}` | The file's design system in one compact read (`ds.index`): per kind (`components`, `styles`, `variables`) `{total, matched, listed, truncated, entries: [{id, name, kind, description?, usageCount, unused, library?}]}`; component sets add `variantProperties`, variables add `collection` and `type`, styles `type`. `usageCount` is the instances of a component (a set counts its variants), the layers linked to a style or bound to a variable. Also `collections` (id, name, modes, variables), `totals` with `unused` counts, an `unused` list (at most `limit`, `unusedTotal`, `unusedTruncated`) and `libraries`: per enabled library `{components, styles, variables: {imported, used}}` for the assets copied into this file. `usage: false` skips counts; `unusedOnly` lists only unused assets; `limit` is per kind (default 50, max 500). Read-only. Takes `document`. |
| `audit_tokens {root?, page?, limit?}` | Visible solid fills and strokes with a literal colour that a colour variable already holds (`lint.tokens`): `{total, listed, hardcoded: [{id, name, field, color, variables}], fixes: [{variable, field, ids}], bound}`. Each fix is a `variable.bind {ids, field, variable}`. Read-only. Takes `document`. |
| `extract_text {root?, page?, limit?}` | Every text layer for copy work and translation (`text.extract`): `{total, listed, truncated?, texts: [{id, name, characters, path, frame, fontSize, maxWidth?, autoResize, styled, inInstance?}]}` in layer order, so one frame's text is together. `styled` marks layers with character runs of their own style or link. At most `limit` (default 500, up to 5000) are listed. Read-only. Takes `document`. |
| `apply_text {changes: [{id, characters}], flatten?, dryRun?}` | Writes new copy into many text layers as one undo step (`text.apply`) and checks the layout: `{applied, unchanged, dryRun, results: [{id, name, changed, fit (ok\|overflow\|truncated), was, lines, height, lost?}], refused: [{id, reason, lost}]}`. A layer with character runs is refused unless `flatten: true`, which drops the runs; `lost` says how many runs, how many characters, links and which properties. `dryRun` reports without changing. Pseudo-localizing for layout stress is `run_command text.pseudoLocalize {root?, page?, expand?, mode? (accent\|expand\|both\|restore)}`: accented letters (placeholders like `{name}`, `<b>`, `%s` stay) and `[ ]` padding, one undo step, with each layer's original kept in plugin data `figcraft.l10n.orig` so `restore` puts back the layers still as it left them; it also lists the layers that then overflow. Takes `document`. |
| `lint_layout {root?, page?, checks?, grid?, limit?, depth?, scope?}` | Layout defects among sibling layers (`lint.layout`). `depth: 1` or `scope: "top-level"` looks only at each root's direct children; overlaps inside one icon, vector drawing, boolean or instance are not reported: `{total, byParent: [{parent, name, count}], listed, truncated?, findings: [{check, ids, message, fix?: {command, params}}]}`. Checks: `overlap`, `misaligned` (edges 0-4 px off a shared line; fix `align.*`), `uneven-gap` (rows/columns of 3+; fix `distribute.*`), `tiny-target` (under 24x24, 44x44 in frames up to 500 wide; fix `node.set`), `off-grid` (opt-in; fix `node.set`). Auto-layout children are skipped. Run a `fix` with `run_command`. Read-only. Takes `document`. |
| `get_board {page?, limit?}` | A whiteboard board as compact JSON (`board.read`; boards only, a design file is refused): `{summary: {sections, stickies, shapes, texts, stamps, connectors, tables, ink}, sections: [{id, name, items: [{id, type, text?, color?, shape?, author?, on?, x, y, width, height}]}], connectors: [{id, from, to, label?, fromText?, toText?}], tables: [{id, section?, rows: [[text]]}], truncated?}`. `type` is sticky, shape, text or stamp; `from`/`to` are a layer id or `{x, y}`; items outside any section come first, with `id` and `name` null. At most `limit` (default 300, up to 5000) objects per list; `truncated` says what was cut and `summary` counts everything. Read-only. Takes `document`. |
| `get_selection_context {limit?, siblings?}` | The user's selection in one call (`selection.context`): `{page, count, layers: [{id, name, type, width, height, parent, frame, family: {name?, twins, sample}, component?: {id, name, props?}, variables: [{field, id, name}]}], containers: [{id, name, width, height, siblings: [{id, name, type, width, height, selected?}], total}], comments: [{id, anchor, author, text, replies}], truncated?}`. `family.twins` counts the likely twins on other screens (`family.find`, score 0.6 and up); `containers` are the parents the layers sit in, outlined without a screenshot; `comments` are the open ones on the selection. An empty selection gives `count: 0`. At most `limit` (default 20, up to 200) layers and `siblings` (default 30, up to 500) per container. Read-only. Takes `document`. |
| `check_accessibility {root?, page?, limit?}` | Accessibility audit beyond contrast (`a11y.audit`): `{issues, checks: {contrast, targets, nonText, alt, readingOrder}, details: {contrast, targets, nonText, alt}}`. Contrast as `check_contrast`; targets: layers with interactions and frames/components/instances named like a button, link, tab, input under 24x24 (44x44 in frames up to 500 wide); nonText: a control's boundary (when it has no text label, or is a field) and its icons need 3:1 (WCAG 1.4.11); alt: images, vectors and groups named icon/logo/image/photo without alt text. Alt text is `set_properties {props: {alt}}` (stored as plugin data `figcraft.alt`, shown by `get_node` as `alt`; `""` marks decorative, `null` clears). Single checks and the full reading order: `run_command` `a11y.checkTargets`, `a11y.checkNonText`, `a11y.checkAlt`, `a11y.readingOrder`. Read-only. Takes `document`. |
| `run_script {code, maxOperations?, timeoutMs?, dryRun?}` | Write to the canvas by code (`script.run`): runs a Rhai script with loops and conditions as one undo step; if it throws or a command fails, nothing changes. Host functions `cmd(id, #{params})`, `find(#{filters})`, `get(id)`, `log(text)`. Returns `{value, logs, created: [ids], changed, deleted, commands, operations}`; with `dryRun`, `{dryRun, wouldChange, created, deleted, count, result}` and the file untouched. Errors name the line and column. `timeoutMs` (default 20000, at most 60000) is the time budget. See [Scripts](#scripts). Takes `document`. |
| `generate_diagram {mermaid, parent?, x?, y?, direction?, dryRun?}` | Mermaid text drawn on a board (`board.fromMermaid`) as shapes joined by attached connectors inside one section, one undo step. Flowchart/graph (TD TB LR RL BT; shapes `[] () {} (()) ([]) [()] [[]] {{}} [//] [\]`; links `-->`, `---`, `-.->`, `==>` with `|label|` or `-- label -->`; chains; nested `subgraph`), `sequenceDiagram` (participants, `->>`, `-->>`, `->`, `-->`, notes, title, autonumber) and `erDiagram` (entities with attributes, relationships). Returns `{rootId, nodes: [{name, id}], edges: [{from, to, id}], warnings}`. Styling lines are ignored with a warning; other unsupported syntax is an error naming the line. At most 200 nodes, 500 edges and 200 subgraphs nested 16 deep. Boards only. See [Mermaid diagrams](#mermaid-diagrams). Takes `document`. |
| `import_html {html | path, parent?, x?, y?, width?, dryRun?}` | Static HTML + CSS to editable layers (`import.html`), best effort and bounded, as one undo step. Block flow becomes a vertical auto layout frame, `display: flex` an auto layout frame (direction, gap, justify-content, align-items, wrap, flex-grow), `display: grid` a grid layout (tracks, gaps, spans), `position: absolute` in a positioned parent an absolute child, `@media` min/max-width at the viewport width, `:first-child`, `:last-child` and `:nth-child(n)`, text a text layer (inline bold, colour, size as ranges), `<img>` with a `data:` URI an image, inline `<svg>` vector layers. Returns `{rootId, created, warnings, truncated?}`; `warnings` lists each unsupported property, tag or selector once. Nothing is fetched. At most 5000 layers and 2 MB. `path` is read inside the allowed read roots. See [Import HTML](#import-html). Takes `document`. |
| `get_design_guidelines {}` | The Markdown design rules stored with the file (`library.guidelines`): `{text, bytes}`. Read-only. Takes `document`. Write them with `run_command` `library.setGuidelines {text}` (up to 20 KB, `""` clears; one undo step); `get_design_context` puts them first in its `hints`. The `create_design_system_rules {target?}` prompt reads variables, styles and components, writes a rules file for the project and offers to store the summary with `library.setGuidelines`. |
| `get_code_connect_map {id?, language?}` | The Code Connect link of a component, set or instance with the import line and the snippet it renders to (`inspect.componentCode`), or without `id` every link in the file (`codeConnect.export`), filtered by `language`. Read-only. Takes `document`. |
| `add_code_connect_map {id, language?, importPath?, name?, template?}` | Links a component (or its set) to a code component (`codeConnect.set`); `{property}` in the template is the instance's value. Returns `{component, language, code, unknown}`. Takes `document`. |
| `diff_documents {a?, b?, version?, limit?}` | Structural diff (`doc.diff`) from `a` (an open file) or a saved `version` to `b` (default the file in front): `{mode, a, b, identical, counts: {added, removed, moved, changed}, changed: [{id, path, type, changes: [{prop, old, new}], moreProps?}], moved: [{id, path, from, to}], added: [{id, path, type, layers}], removed, truncated?, note?}`. Layers match by id for a version and by page/name path for two files; added and removed list the top layer of each subtree; at most `limit` (default 50, up to 1000) items. Z-order changes are not reported. Read-only. Takes `document`. |
| `summarize_document {budgetTokens?}` | A token-budgeted overview (`inspect.summary`): counts of pages, layers, components, instances, styles and variables; per page the top-level frames with size, child and layer counts; the largest text; repeated element families; the calls to drill in with. Fits `budgetTokens` (default 2000, 100-50000) by showing fewer frames, headings and families, not by cutting off: `more*` fields count what is left out, `level` is the detail shown (0 most), `overBudget` when nothing fits. Read-only. Takes `document`. |
| `diagnostics {}` | `{backend, attached, mcpServer: {pid}, requests: {inFlight: {id, tool}, queued, cancelledBeforeStart, lastFinished: {tool, ms, failed}}, target, autoSave, documents: [{index, id, name, path, owner, untitled, hasFile, saved, dirty, changedOnDisk, lastSaved, autoSaveNote, active}]}` from the engine command `doc.status`. `attached` is true when the FigCraft app is driven. `changedOnDisk`: the file changed on disk since the document was read or saved. `lastSaved`: the file's modification time (ISO 8601 UTC), null without a file or for a file outside the agent's folders. `untitled` / `hasFile` say whether the document has a file, `saved` that it has one and no unsaved changes, and `autoSaveNote` says plainly what saving cannot do (untitled: auto-save skips it; outside the folders the agent may write: `save_file` is refused, though the app window's own auto-save may still write it); it is null otherwise. `owner` is the agent connection that opened the document (absent for the user's own). `path` is null for an untitled document and for AI agents, as in `doc.list` (#1117). |
| `export {ids, format, scale \| size, path?, bleed?, cropMarks?, bleedMarks?, cmyk?, contentsOnly?, includeBoundingBox?, svgOutlineText?, svgIdAttribute?, svgSimplifyStroke?, vdCompat?, colorProfile?, quality?}` | png, jpg, svg, webp, pdf, xml (an Android Vector Drawable: `svgIdAttribute` writes `android:name`, `vdCompat` is `bestEffort` (default: approximated with a warning), `exact` (left out with a warning) or `ignore` (no warnings: overlapping layer opacity dropped, even-odd fills kept as `fillType="evenOdd"`, diamond gradients left out), and the result lists `warnings` for what was changed or left out), or `fig`: the whole file as `.fig`, experimental (see Exporting `.fig` files below); `size` is `2x`, `512w` or `512h`; `quality` is the JPG quality, 1 to 100 (default 90). The image covers what the layers paint (shadows towards their offset, strokes, unclipped children, a mask group's mask; hidden layers take no room; a slice is its area with everything under it, or only the frame or group it sits in while `contentsOnly` is on); `contentsOnly: false` also draws every other layer showing in that area, `includeBoundingBox` exports the layers' own boxes; SVG: `svgOutlineText: false` keeps `<text>`, `svgIdAttribute` writes unique ids from layer names, `svgSimplifyStroke: false` writes every stroke as an outline; png, jpg and webp: `colorProfile` is `sameAsFile` (default: the document's profile), `srgb` or `displayP3`, the pixels converted (out-of-gamut colors clip) and the file tagged for it (SVG, PDF and XML are always sRGB). The same options go in export settings (`export.add` / `export.update`). PDF: frames one page each (sized in points), anything else together on one page; print options: `bleed` (points or a length like `"3mm"`, `"0.125in"`), crop and bleed marks, CMYK colour (see Exports below), also taken by `file.export`, `file.exportLayers`, `file.exportFramesPdf` and stored per export setting by `export.add` / `export.update`; `run_command` `file.exportFramesPdf {page?, path?}` writes every top-level frame of a page. Without `path`, images come back as MCP image content, SVG as text, XML as text followed by `{format, bytes, warnings}`. Layers' own export settings: `run_command` with `export.add` / `export.update {index, size?, suffix?, format?}` / `export.remove` and `file.exportLayers {ids?, dir?, assets?}` (every layer once per setting, named `<layer><suffix>.<format>`, a slash in a layer name making a folder; `assets: true` exports the Inspect tab's assets instead: icons as SVG, images as PNG). |
| `export_many {ids?, formats?, scales?, naming?, flatten?, dir?, iconPreset?, currentColor?, ...}` | Engine `file.exportMany`. An unknown key is an error. A `/` in a layer name makes folders under `dir` (`state/win/dark` is `dir/state/win/dark.png`); `flatten: true` turns it into `_` instead. `export` and `export_many` create missing folders of `path` / `dir`. Each layer (default the selection, else the page's top-level layers) on its own, in every format of `formats` (png, jpg, webp, svg, pdf, xml; default png) at every scale of `scales` (default 1; svg, pdf and xml ignore them), with no export settings on the layers: 6 icons as png and svg at 1x/2x/4x is one call. `naming` is a template with `{name}`, `{id}`, `{scale}`, `{format}`, `{ext}` (default `{name}@{scale}x.{ext}` for raster with several scales, else `{name}.{ext}`; `/` makes folders, repeated names get ` 2`). With `dir` the files are written there and each entry has its `path`; without it they come back base64-encoded in `data` as `{name: base64}`. At most 1000 files. The SVG icon preset below applies to its SVGs. `naming` also takes `{key}` (the layer's key, else its name); with `dir`, `skipUnchanged: true` does not rewrite a file that already holds the same bytes, and its entry says `unchanged`. |
| `export_by_settings {dir, root?, overwrite?, limit?}` | Engine `export.assets`. Writes every layer with saved export settings (`run_command export.add`) under `root` (default the page) to `dir` in one call: one file per setting, named as `file.exportLayers` names them (`<layer><suffix>.<format>`, `/` in a layer name makes folders, repeats get ` 2`), plus `manifest.json` (`{files: [{name, id, format, scale, bytes}]}`). `dir` must be inside the allowed write root (`--automation-write-root`), like every file the engine writes. An existing file of the same name, `manifest.json` included, is an error and nothing is written unless `overwrite: true`. More than `limit` files (default and maximum 200) is an error, not a partial export; so is a root with no export settings. Returns `{dir, written, files: [{name, id, format, scale, bytes, path}], manifest}`. Takes `document`. |
| `export_source {path?}` | Engine `file.exportSource`. The whole document as canonical plain-text JSON Lines (sorted keys, no volatile fields, one line per layer; see [source-format.md](source-format.md)). Without `path` the text comes back as `source`; a path with an extension is written as one file, a path without one as a folder with `design.jsonl` and `images/<hash>`. Read it back with `file.importSource`. |
| `lint_icons {ids?, grid?, strokeWeight?, cap?, join?, color?, padding?, tolerance?}` | Engine `inspect.lintIcons`, read-only. `ids` is an icon-set frame (its small frames, groups and shapes are the icons) or icons. Reports `size` (box differs from `grid`, default 24), `stroke-width`, `stroke-cap`, `stroke-join`, `corner-radius`, `color` (against the value given, else the most common one in the set), `pixel-grid` (edges on whole pixels, on half pixels for odd stroke widths), `padding` (art plus half its strokes within `padding`, default grid/12, of the edge) and `naming` (default names, repeats, mixed styles). Returns `{icons, grid, expected, issues: [{rule, severity, id, name, message, found, expected, fixable, fix?: {command, params}}], total, truncated, fixable, counts}`; a `fix` is a `node.set` you run with `run_command` or together with `batch`. |
| `export_tokens {format?, collection?, modes?, path?}` | Engine `variable.exportTokens`. `format` `dtcg` (default): Design Tokens Format Module (2025.10) files, one per collection and mode, `{files: [{name, collection, mode, tokens}]}` (the format module leaves modes to a separate resolver, so each file is a complete standalone tree); names split on `/` into groups, a variable that is also a group gets `$root`; colours are `{colorSpace: "srgb", components, alpha?, hex}` converted from the document's colour profile to sRGB, lengths `{value, unit: "px"}`, unitless numbers (opacity, font weight) plain `number`, strings and booleans `string` / `boolean` (not types of the format: tools that only know the standard ones ignore them); aliases `{group.token}` (`{Collection.group.token}` into another collection). `css`: custom properties, the first selected mode on `:root`, every other on `[data-theme="<mode>"]`. `tailwind`: `{theme: {extend: {colors, borderRadius, fontSize, spacing, fontFamily}}, text}` with `var(--name)` values and an `@theme static` stylesheet defining those same names, named as `inspect.code`'s Tailwind utilities read them. `json`: the local variables JSON. A variable with scopes, code syntax or hidden-from-publishing carries them in `$extensions["com.figcraft"]`, and import restores them. `dtcg-styles`: `{files: [{name: "Styles.tokens.json", tokens}], skipped}`, text styles as `typography` (fontFamily, fontSize, fontWeight, letterSpacing, lineHeight as a multiplier), effect styles as `shadow` (an array when stacked, `inset` for inner shadows; blur-only effects are skipped), paint styles as `color` or `gradient` (stops; kind and handles in $extensions) and, under a `Border/` or `Stroke/` folder, as `border` with a placeholder 1px width flagged `widthAssumed`; grid styles and image paints are skipped. Variables bound to a style field become `{Collection.group.token}` aliases. `style-dictionary`: `{files}` with `style-dictionary.<collection>.<mode>.config.json` (css/variables, `:root` for the default mode, `[data-theme="<mode>"]` otherwise) and `tokens/<collection>.<mode>.tokens.json` per mode in the strings Style Dictionary v4 reads (`#RRGGBB`, `16px`), plus `tokens/Styles.tokens.json`; an alias into another collection does not resolve inside one config. `resolver`: `tokens.resolver.json` (DTCG resolver 2025.10 draft: `sets`, `modifiers` with a context per mode, `resolutionOrder`) and the token files it references. `swift`: `text`, the default mode under the iOS code syntax (`Color.brand` becomes `extension Color { static let brand }`, another `Type.name` an `enum Type`), a type `<Collection>` for names without one and `<Collection><Mode>` for other modes. `kotlin`: Compose `Color(0xAARRGGBB)`, `16.dp`, `const val`, in an `object` named the same way from the ANDROID code syntax. `android`: `values/colors.xml`, `values/dimens.xml` (default modes) and `values-night/colors.xml` (a mode named Dark); other modes, strings and booleans are listed in `skipped`; `@color/x`, `@dimen/x`, `R.color.x` and `R.dimen.x` code syntax name the resource. Names that code syntax cannot declare (calls, deeper paths) get a generated name. `modes` limits the modes (names or ids). `path` writes the file (a folder for the multi-file formats, subfolders created). Read it back with `run_command` `variable.importTokens {files: [{tokens, mode}], collection?}` (a single `{tokens, mode?}` too): colour, dimension (px, rem), number, fontWeight, fontFamily, string and boolean tokens become variables, aliases are kept, other types are skipped with a warning; the round trip of an export is exact. |
| `check_contrast {ids?, level?, all?}` or `{fg, bg, fontSize?, bold?}` | Engine `a11y.checkContrast` / `a11y.contrast`, read-only. Text layers (default every one on the page) against what is painted behind them: the layers before the text in document order whose box holds its centre, solid fills blended from the top down to the first opaque one over the page colour. Gradient, image, pattern or blended fills behind make the result `unknown` (listed in `unknown`, not guessed). WCAG 2.x ratio against AA (4.5, large text 3) or AAA (7, large 4.5) by font size and weight (large: 24 px, or 18.66 px bold), plus APCA Lc (75 body, 60 large, simplified guidance). One entry per variable mode (`mode` "Collection/Mode") when the text or a background is bound to a colour variable. Returns `{level, checked, failures: [{id, name, mode, fg, bg, ratio, requiredRatio, apcaLc, fontSize, large, boundVariable?, fixable, suggestion: {textColor, ratio}}], unknown, passed}` (`all: true` adds `results`). Boxes are bounding boxes: rotation, ellipse and vector outlines, masks and strokes are not followed. With `fg` and `bg` it checks one pair (`#767676` on `#FFFFFF` is 4.54). |
| `fix_contrast {ids? \| root?, level?, prefer?, dryRun?}` | Engine `a11y.fixContrast`. For each text layer that fails `check_contrast` (default the whole page) it sets the nearest colour that reaches the required ratio, as one undo step: the lightness moves the least needed, towards black or white, with hue and saturation kept; with several variable modes the colour must pass in all of them. `prefer: "background"` changes the one plain opaque solid layer behind the text instead, and falls back to the text colour when the background is anything else; a background shared by several texts changes once (the others are `skipped`, run again to re-check). Colours bound to a variable are never unbound: the layer is in `skipped` with `reason` and the `variable` to change. Text with several fills or a layer opacity under 100% is skipped too. `dryRun` returns the plan only. Returns `{level, dryRun, changed: [{id, name, changed: text\|background, layer, from, to, ratio, required}], skipped: [{id, name, reason, variable?}], unknown, remaining? (failures left after applying)}`. Takes `document`. |
| `screenshot {ids?, scale?, maxSize?, window?, cvd?, marks?, markDepth?}` | PNG of the page (with background) or of layers, scaled to fit `maxSize` (default 1600). `marks` (set-of-marks for vision models; `true` or `{ids?, style?, limit?}`) draws a white-on-dark numbered badge at the top left of each marked layer (default the rendered layers, or the page's top-level layers) and of its children down to `markDepth` (default 1; 0 = only the layers themselves; up to 5), nudged to stay inside the image and clear of each other; `style: "id"` prints the layer id instead of 1, 2, 3; at most `limit` badges (default 60, up to 200, then `marks.truncated`). The text result gets `marks: {style, badges: [{badge, id, name}], truncated?}`. Layers outside the picture and hidden layers get no badge; not with `window`. `window: true` captures the app window in front when attached, a window id (see Windows below) that window. `cvd` (`protanopia`, `deuteranopia`, `tritanopia`, `achromatopsia`) shows it as a person with that colour vision deficiency sees it (Machado, Oliveira and Fernandes 2009 matrices at full severity, applied to linear RGB; achromatopsia is relative luminance). `export` takes `cvd` for PNG too; `run_command` `a11y.simulate {cvd, ids?, scale?, path?}` does both in one step. |
| `open_file {path, variables?, reload?, focus?}` / `save_file {path?}` | With an attached app `open_file` opens the file in a background tab and makes it the target document (`focus: true` also switches the window to it); see Target document, many documents, copying and versions. `save_file` says `"unsavedBefore": true` when the attached app's window had unsaved changes before the call (the person's changes are written too) and `"changedOnDisk": true` when `doc.status` reported that the file on disk differs from what the document last read or saved. Open `.figcraft`, `.json` (FigCraft JSON or REST API file JSON with its variables, see below), `.fig` or FigJam `.jam` (best effort, see below), `.sketch` (Sketch 48 and newer, best effort), `.svg` (see Importing SVG below) or an image; save as `.figcraft`. `open_file` returns `opened` (for a file opened anew, a `summary` of `name`, `pages`, `layers` and `images`, and `warnings` or `repairs`; a file that was already open gives its `index`, with `stale: true` when the file changed on disk since that tab read or saved it; `reload: true` reads it again into the tab, refused while the tab has unsaved changes) and the document's `document` outline. |
| `undo` / `redo` | Step through history. |
| `history {limit?, revertTo?, hash?}` | The active document's undo stack as data (engine `history.list`, `history.revertTo {index}`, `history.hash`). Default: the newest `limit` (1–200, default 20) steps, oldest first, then the redo steps: `{entries: [{index, label, changedIds, changedCount, time, kind, applied}], applied, total, hash}`. `label` is the batch's `label` or the command's menu label (a generic "Create layer" becomes `Create layer "Card"` or `Create 6 layers`); `changedIds` are the layers the step added, removed or edited (pages left out; at most 200, `changedCount` is the full count); `time` is Unix seconds; `kind` is `edit`, `batch` or `restore` (a version restore). `index` n is the state just before that entry, so `revertTo: n` undoes (or redoes) every step from there in one operation and returns `{applied, total, hash, previousHash}`; `total` is the latest state. It is refused across a `restore` entry and in a live session. `hash` is a 64-bit FNV-1a hash of the document's content: equal documents have equal hashes, so an agent can check that a revert restored the state it expected. `hash: true` returns just `{hash}`. |
| `auto_name_layers {ids?, scope?, dryRun?}` | Engine `layer.autoName`: renames generic names (`Vector`, `Rectangle 12`, `Frame 5`, `Group 3`, `Ellipse`, `Text 2`; a name is generic when it is one of Vector, Rectangle, Ellipse, Line, Polygon, Star, Frame, Group, Union, Subtract, Intersect, Exclude, Boolean, Text with an optional number) by the rules below, as one undo step. `ids` (default the selection) are the roots; `scope` is `selection`, `page` or `document` (default the selection, or the current page when nothing is selected). `dryRun: true` changes nothing. Returns `{renames: [{id, from, to}], count, dryRun}`. |
| `pointer {kind, x, y, to?, steps?, tool?, shift, alt, cmd, pressure?, pressureTo?}` | Mouse gestures in page coordinates with the current tool: `click`, `double`, `drag`, `down`, `move`, `up`, `hover`. A dragged layer drops into the frame or auto layout slot under the pointer, except one inside a group, a boolean group or an instance (outside its slots), which only moves. `pressure` (0–1) is pen pressure; a drag goes from `pressure` to `pressureTo` (see Brushes and pen pressure). |
| `key {key, shift, alt, cmd}` | A shortcut or key as if typed on the canvas (every default shortcut, tool keys, Escape, Delete, arrows, number keys for opacity, arrows that pan the view when nothing is selected; while editing text, the text shortcuts and then text editing keys). Keys are names like `A`, `0`, `Enter`, `ArrowLeft`, `=`, `/`, or egui's (`Plus`, `Questionmark`); `cmd` is Cmd on macOS and Ctrl elsewhere. |
| `type_text {text, id?}` | Type into the text being edited, or replace the contents of text layer `id`. |
| `inspect_ui {}` | Tool, view and status (and panels, timings and the app's `windows` when attached). |
| `wait_for_changes {after?, timeoutMs?, topics?, limit?}` | Wait for new comment events in the attached app; returns pending events at once, else waits up to `timeoutMs` (default 20 s, max 25 s). Pass the returned `cursor` back to keep watching. Headless returns immediately. |
| `get_metadata {nodeId?, depth?, maxNodes?}` | Sparse XML outline of a layer (default the current page): `<frame id name x y width height>` per layer, x/y relative to the parent, `hidden="true"` for invisible layers, `omitted="N"` for children not shown. `depth` 0–32 (default 4), `maxNodes` 1–5000 (default 500); a cut outline ends with a `<!-- truncated -->` comment. Engine command `inspect.metadata {id?, depth?, maxNodes?}` → `{xml, nodes, truncated}`. |
| `get_variable_defs {nodeId?}` | The variables a layer, its descendants and their styles use, `{name: value}`, resolved in the layer's modes (colours as hex, numbers and booleans as strings). Default the selection. Engine command `inspect.variableDefs`. |
| `get_design_context {nodeId?, language?, depth?, include?}` | Everything to implement a layer in code: `code` (HTML + CSS by default; `language` as `inspect.code`, cut at 60,000 characters with `codeTruncated`; a mapped (Code Connect) instance shows its snippet in place of generated markup), `properties` (as `inspect.properties`), `variables`, `assets` (as `inspect.assets`) and an `outline` (as `get_metadata`, `depth` default 3). `include` (a name or list of `instances`, `annotations`, `devResources`, `status`, `comments`, `bindings`, `interactions`, `hints`, or `all`; default all but `comments` and `interactions`) adds, for the layer and its descendants: `instances` [{id, componentName, mainId, codeConnect? {importPath, name, snippet}}], `annotations`, `devResources` [{layer, name, url}], `status` {status, changed, note?}, `comments` (open threads pinned inside, text only), `bindings` [{id, name, bound {property: {variable, collection, value, css: `var(--name, raw)`}}}], `interactions` [{id, name, trigger, actions, durationMs}] and `hints` (priority order: mapped components, then tokens, then raw values). Lists stop at 100 entries; `truncated` names the cut ones. Default the selection. Engine command `inspect.codeContext`. |
| `search_design_system {query, types?, limit?}` | Components, variables and styles whose name or description matches `query` fuzzily (case-insensitive; empty lists all). A component set is also found by its variants' names (`State=Default` finds the set "Row"). Scores: exact name 100, prefix 90, match at a word start 80, substring 70, letters in order (`stdf` finds `State=Default`) up to 50 when adjacent and none below 10; a description counts half, a variant name 0.9. `types`: `component`, `variable`, `style` (default all); `limit` per kind 1–200 (default 25), best score first. Returns `{components, variables, styles, total, semantic}`; each hit has `score` and `matchedOn` (`name`, `description` or `variant`; components also `matchedVariant: {id, name}`), `total` counts every match, variants are listed under their set. `semantic` is always `false`: there is no embedding or meaning-based search. Engine command `inspect.searchDesignSystem`. |

`auto_name_layers` rules (fixed, in this order; a layer whose name is not generic is never touched, nor is anything inside an instance; parents are renamed before their children, and a child uses its parent's new name). The *context* of a layer is the name of its nearest ancestor with a non-generic name (a variant stands for its component set; pages do not count).
1. Text layer: its content on one line, cut at 40 characters (an empty text is left alone).
2. Frame or group holding exactly one non-empty text layer: that text. Otherwise `<context>/frame` or `<context>/group`; no context, no rename.
3. Vector or boolean group, at most 64 x 64, in an icon frame (a frame, component or group named `icon…`, or at most 64 x 64 and holding only vectors, shapes and groups): `icon/<context>`; when the context already starts with `icon/`, `<context>/path` (vector) or `<context>/shape` (boolean). No context: `icon`.
4. Rectangle or ellipse covering at least 90% of its parent's width and height: `button/bg` inside any ancestor whose name contains `button` or `btn`, else `<context>/bg` (no context, no rename).
5. Any other shape inside a button ancestor: `button/<shape>`.
6. Any other shape: `<context>/<shape>` (no context, no rename). `<shape>` is `path` (vector), `shape` (boolean group), `rect`, `ellipse`, `line`, `polygon` or `star`.
Siblings never end up with the same proposed name: the second gets `-2`, the third `-3`. A second run changes nothing.

These four mirror the read tools of the Figma MCP server (`nodeId` is a FigCraft layer id, an integer). `screenshot` is Figma's `get_screenshot`; writes go through `run_command` / `batch`. Not provided: Code Connect map tools, `whoami`.

### Bulk-edit safety

Every write tool (`run_command`, `batch`, `create_node`, `set_properties`, `propagate_change`,
`run_script`, `apply_text`, `import_html`, `generate_diagram`, `fill_instances`, `swap_component`,
`replace_color`) takes `maxAffected`, `as` and (all
but `propagate_change`, whose `confirm` applies the change) `confirm`. The checks hold for AI
agents (calls through the MCP server or `engine.execute {agent}`), not for the person in the
window.

- **`maxAffected` guard.** A call that would change more layers than `maxAffected` (default 200,
  or the server's `FIGCRAFT_MAX_AFFECTED`) is refused with the count, a sample of 10 ids and the
  hint to narrow the target (`ids`, `where`) or pass `confirm: true`; nothing is changed. The
  engine counts with a dry run first, so the command runs twice; a layer counts when it was
  created, deleted or edited (a parent that only gained or lost children does not). A batch or
  script counts everything it does. A batch with a step that cannot be dry-run (a file save) is
  not pre-counted. `propagate_change {confirm: true}` is refused over the limit too: pass a larger
  `maxAffected`. Previews and `dryRun` calls change nothing and are not guarded. The generic
  parameters also work inside `run_command` params: `maxAffected`, `confirm`, `as`, `withChanged`.
- **`changed` summary.** The result of every write carries `changed: {count, ids (up to 10),
  more?, props?, created?, deleted?, noop?}`: how many layers it affected, which fields differ
  (file-format names: `opacity`, `fills`, `transform`, ...), and `noop` for the layers it
  targeted and left as they were, so an agent knows an update did nothing. A command result that
  already has a `changed` field (`propagate_change`, `run_script`) gets the summary as `affected`,
  and a result that is an array (`batch`) gets it as a second text block `{"changed": {...}}`.
- **Scope fence** (`run_command`): `scope.set {ids?, pages?}` limits an agent's edits to those
  layers (and what is inside them) and pages; an edit that touches a layer outside, alone or in a
  batch or script (rolled back whole), is refused naming the fence. A fenced container may gain
  and lose children. `scope.get` reads it, `scope.clear` lifts it. Off by default, kept per file
  tab for the session, not saved in the file.
- **Locks by owner** (`run_command`): `lock.set {ids?, owner?}` locks layers (the `locked` flag
  plus `figcraft.lockOwner` in plugin data, so it is saved with the file); `lock.release
  {ids?, owner?}` releases the ones the owner holds (with `owner` and no `ids`: all of them);
  `lock.list {owner?, limit?}` shows them. An agent's edit to a layer locked by another owner is
  refused naming the owner, unless the call's `as` is that owner's label; `as` is also the default
  `owner` of `lock.set` and `lock.release`. Layers locked without an owner (by hand) are as
  before. Only the person can release another owner's lock (`lock.release {force: true}`).

### Compact layer trees

`inspect_document` and `get_node` accept `fields`, an array of exact, case-sensitive top-level node
keys, applied to every layer and page. For example, `fields: ["name", "type", "width", "height"]`
leaves out paints and text properties; `fields: []` keeps only ids and structure. `id`, `children`,
depth-boundary `childCount` and the transport's `truncated` marker are always kept (`truncated` is
not a selectable field). Unknown keys or wrong types
are errors; an unknown key's error lists the valid keys. Document metadata stays unchanged.

`outline: true` selects `id`, `name`, `type`, `characters`, `mainComponentName` and `visible`, plus
structure. Text is cut after 120 characters, with ASCII `...` only when longer. Selecting
`visible`, explicitly or through outline, reports a boolean even for visible layers and pages;
without these options the output stays sparse. `outline: true` cannot be combined with `fields`;
`outline: false` can. Both options keep the existing depth and response-size limits.

`get_metadata` (`inspect.metadata`) overlaps with `outline: true` only in purpose: it returns a sparse
XML outline with geometry (x, y, width, height) and an `omitted` child count, not JSON. Use
`get_metadata` to see where layers sit; use `fields` / `outline` on `get_node` and
`inspect_document` when you want JSON with chosen properties (for example `characters` or
`mainComponentName`).

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inspect_document","arguments":{"depth":6,"outline":true}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_node","arguments":{"id":3,"depth":2,"fields":["name","width","height"]}}}
```
| `agent_folders {}` | Where FigCraft opens and saves files for agents: `{read_folder, write_folder, confined}`, the folders this session's file access is confined to (the window's answer while it is open, otherwise the headless session's); `null` for a direction it may not use, `confined: false` for a window attached with `--attach` that has no roots. |

### Design context

`design_context` (the command `inspect.designContext`) reads the selection, or `ids`, or `scope`
(`selection`, `page`, `document`; with nothing selected, the page). The result is one JSON object:

| Key | What it holds |
|---|---|
| `version` | The format's version; fields can be added without changing it |
| `document` | `name`, `page`, `colorProfile` |
| `target` | `source` (`selection`, `ids`, `page`, `document`), `ids`, `layers` in the tree |
| `nodes` | The tree, below |
| `variables` | By id: `name`, `collection`, `type`, `codeSyntax`, and `modes` with each `mode`'s stored `value` and `resolved` value. The tree's layers and shared styles bind them, or another one reads them as an alias or in a colour calculation |
| `styles` | By id: the shared styles the tree uses |
| `components` | By id: `name`, `type`, `properties` with variants, `codeLinks` |
| `fonts` | `family`, `styles`, and whether it's `installed` |
| `assets` | What `inspect.assets` lists, for the layers in the tree |
| `responsive` | What the designer stated about other screen sizes, as `responsive.list` gives it for the target: `explicit`, `versions`, `rules`. Nothing is inferred from names or sizes |
| `missing` | `{what, why}`: what the design doesn't specify. Says that the file stores no breakpoints unless `responsive` is `explicit` |
| `truncated` | When `depth` or `maxNodes` cut the tree, or `maxBytes` made the tool ask for fewer layers: `layersLeftOut`, `assetsLeftOut`, `depth`, `maxNodes`; and `variables` when aliases went deeper than the 10,000 variables followed |

Each layer in `nodes` has `id`, `name`, `type` and:

- `explicit`: what the designer set, with the keys of `get_node`.
- `derived`: what the file worked out: `absoluteBounds`, `rotation`, `gridCell`, a position in an auto
  layout flow, and a size that Hug, Fill or auto-sizing text decides.
- `tokens`: bound variables by field, and shared styles as `style.fill`, `style.text[0..5]` and so on,
  with the `name` of each. `explicit` holds the value they resolved to.
- `unsupported`: `{property, why}` for what has no direct CSS equivalent. The value stays in `explicit`.
- `code`: for a component or instance connected to code, per language, `{language, importPath, name,
  source?, notes?, code}`, with the instance's own values in `code`. A connected instance stops there: `childCount`
  says what it holds, and `get_node` reads it.
- `children`, or `childCount` where the tree stops.

Values are the file's own. Nothing is converted to CSS or guessed. Hidden layers are in the tree, with
`visible: false` in `explicit`.

### Asset handoff

`export_assets` (the command `file.exportAssets`) hands a design's assets to a code project. It writes
to `dir`, absolute or relative to where the MCP server runs, and only lists them with `dryRun`. The
files the call writes are confined like any other (see Confining file access).

- **Images** are the bytes the file holds, never re-encoded: `source: "original"`.
- **Vectors** go through the SVG export: `source: "vector"`.
- **Layers with export settings** go through those settings: `source: "rendered"`, or `vector` for
  SVG. Their images are listed as originals too.

Each file is named `<first 16 hex digits of its SHA-256>.<extension>`, so one asset has one file, used
by every layer in `layers`. Exporting again rewrites nothing unless the file there differs
(`written`, `reused`). `adjustments` lists what a layer does that isn't in the image's bytes (filters,
crop, rotation, opacity), which code has to apply. `skipped` says why an asset couldn't be handed over,
and hidden layers stay out. It reads what `inspect.assets` finds, up to 200 layers per call
(`truncated` says so).

Fonts are never exported. The file holds only family and style names, and `design_context` lists them
under `fonts`. Their licences are for the project to check.

### Visual verification

`compare_design` (the command `inspect.compare {id?, path | data}`) checks a built page against the
frame it was built from (a frame, a component or an instance; any other layer, given or selected, is
refused, since its result would look like a real answer), one at a time, on this computer, with a
capture the agent's own browser tools made. FigCraft doesn't drive a browser, and no image leaves the
computer through it.

1. Read the frame's size from `design_context` (or `get_node`): its width and height are the
   browser's viewport in CSS pixels. Each result repeats it as `viewport`.
2. Size the browser to it and capture the page to a file, for example with Playwright:
   `await page.setViewportSize({width: 1440, height: 900}); await page.screenshot({path: "shot.png"})`.
3. Call `compare_design {id: <the frame's id>, image: "shot.png"}` (absolute or relative to where the MCP server runs; the
   file is read like any other, inside the automation roots when they are set).
4. Fix the layers in `differences` and repeat from step 2.

| Key | Meaning |
|---|---|
| `differences` | The layers that differ, largest first and at most 100, each on the deepest layer it belongs to: `id`, `name`, `type`, `kind`, `percent` (of the layer's own area), `expected` and `actual` mean colours, `offset` and `note` |
| `kind` | `position` with `offset` in CSS pixels, `color`, or `content` for anything else |
| `note` | On text: check the font, size and line height first. Text is held to twice the tolerance, since fonts and antialiasing differ between renderers |
| `total` | How many layers differ, listed or not |
| `capture` | `width`, `height`, `density` (device pixels per CSS pixel, from the widths unless given), `sameSize`, `cssWidth`, `cssHeight`. A page that isn't the frame's size is the first thing to fix |
| `changedPercent` | How much of the frame differs, to one decimal. Not a score: fonts and antialiasing always differ a little |
| `truncated` | `maxLayers` when the frame has more than 5,000 visible layers: those past it weren't looked at. `matchedByBox`: how many layers were matched by their whole box, not the shape they draw (past 300 drawn), so a see-through part of one may hide a difference of a layer under it |

`tolerance` (default 24 of 255) is how different a pixel must be to count. A layer is listed only
when at least 2% of the pixels it owns (those no layer above it claims) differ by more than that, so
a smaller difference, such as a few stray pixels or a thin line on a large background, isn't listed,
and `changedPercent`, rounded to one decimal, can read 0 for it. Moves of more than 16 compared
pixels show as `content`. Only the area both images have is compared, so content scrolled out of the
capture needs a full-page capture. A clean result (`total` 0) says only that no layer looked at
differs by that 2% in the area compared; it doesn't verify the rest of the frame (see
`capture.sameSize` and `truncated`), and it isn't proof the pages are identical.
Images are compared at up to 2,000 pixels a side, the larger of the frame and the capture setting
the scale. Each layer claims the pixels it draws on, so a see-through part of a shape leaves a
difference to the layer under it.

### Building from a design

The `implement_design` prompt takes an agent through building the selected design in a codebase with
these tools: `design_context` for what the designer set, `component_mappings` and `sync_mappings` to
reuse connected components, `export_assets` for the files, the annotations and `responsive` for what
the design states beyond its size, and `compare_design` to check the result. It tells the agent to
ask when nothing is selected and before changing the design, and to report what it approximated,
assumed or couldn't check instead of presenting it as done.

### Compact layer trees

`inspect_document` and `get_node` accept `fields`, an array of exact, case-sensitive top-level node
keys, applied to every layer and page. For example, `fields: ["name", "type", "width", "height"]`
leaves out paints and text properties; `fields: []` keeps only ids and structure. `id`, `children`,
depth-boundary `childCount` and the transport's `truncated` marker are always kept (`truncated` is
not a selectable field). An unknown key is an error that lists the valid keys; a `fields` that is
not an array of strings, or an `outline` that is not a boolean, is an error too. Document metadata
stays unchanged.

`outline: true` selects `id`, `name`, `type`, `characters`, `mainComponentName` and `visible`, plus
structure. `characters` is cut after 120 characters (Unicode scalars), with ASCII `...` appended
only when longer. Selecting `visible`, explicitly or through outline, reports a boolean even for
visible layers and pages;
without these options the output stays sparse. `outline: true` cannot be combined with `fields`;
`outline: false` can. Both options keep the existing depth and response-size limits.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inspect_document","arguments":{"depth":6,"outline":true}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_node","arguments":{"id":3,"depth":2,"fields":["name","width","height"]}}}
```

### Starter templates

An agent can start from a template instead of an empty page. `run_command {command: "template.list"}`
returns the starter templates, each `{id, name, description, kind, size}` (`kind`: `app`, `website`,
`kit` or `media`): `mobile-app`, `landing-page`, `dashboard`, `design-system`, `wireframe-kit`,
`social-posts`, `slides` and `icon-set`. `run_command {command: "file.newFromTemplate", params:
{template, name?}}` builds one as a new, unsaved document, makes it the active one and returns
`{index, template}`; open documents are left alone. The templates are built in code from the same
commands an agent uses (frames with auto layout, components and instances, colour and text styles,
variables with Light and Dark modes, prototype links), so everything in them is editable; their
content is synthetic. Building one takes from about 10 ms to about 190 ms. Without `template` the
command returns `{templates}` (in the app it also shows the home screen's Templates tab).
`help.gettingStarted {show?}` shows (or with `show: false` closes) the home screen's Getting started
tips; headless, it only sets the preference.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"file.newFromTemplate","params":{"template":"dashboard"}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"export","arguments":{"format":"png","path":"dashboard.png"}}}
```

### Filling copies with data

`data.fill {id, rows, gap?, formats?, dir?, format?, scale?}` repeats a frame once per row (a carousel, a set
of posts, a card per item) in one undo step: each key of a row names layers in the copy, and a
string (or number) sets their text, `{text?, fill?, visible?}` sets more; `name` names the copy
(default "<frame> <n>"). Copies go in a row to the right, `gap` apart (default 100). With `dir`, each
copy is exported there as `<name>.<format>` (png by default) after the edits land. Returns `{ids,
missing (keys no layer is named), files?, errors?}`. `errors` lists the exports that failed as
`[{id, path, error}]`; the copies stay, and the files that were written are in `files`.

Copy that changes length per row can size itself: `{"Headline": {"text": "…", "fit": {"maxLines": 2}}}` runs
`text.fit` on those layers after the text is set.

`formats: [{name?, width, height}]` makes every row once per size: the copy is resized so its auto layout
reflows, named `<name>-<format name>` (default `<width>x<height>`), and placed under the row's previous
format. Text `fit` runs after the resize. Use case: one call turns a 1080×1350 post into feed, story
(1080×1920) and square (1080×1080) files for each slide of a carousel; the frame must be auto layout (fixed-
position children keep their place).

`text.fit {ids?, maxLines?, minSize?, orphans?}` gives a text layer with a fixed width (auto height or fixed size)
the largest font size, down to `minSize` (default 60% of the current), at which it stays within `maxLines` lines
and its box's height. Every style run scales by the same factor. A one-word last line (an orphan) is avoided by
shrinking up to 8% more, else by keeping the last two words together with a no-break space. A one-word paragraph after a hard line break is not an orphan. Text never
grows, text that already fits keeps its exact size, and sizes round to a tenth without going below `minSize`.
Returns `{fitted: [{id, fontSize, lines, fits, orphan}]}`. Use case: a carousel slide "Lighthouse 100. Loads in under
1s." at 96px broke into three lines with "1s." alone; with `fit: {maxLines: 3}` it is two balanced lines.

```json
{"command": "data.fill", "params": {"id": 80, "dir": "out/carousel", "scale": 1, "rows": [
  {"name": "01-cover", "Headline": "Your website and AI chat assistant in 7 days", "Badge": {"visible": true}},
  {"name": "02-proof", "Headline": "Lighthouse 100, loads in under a second", "Badge": {"visible": false}}
]}}
```

### Boards

A board is a file of its own kind for thinking together: `file.newBoard {name?}` opens one (its
page is light; `inspect_document` says `kind: "board"`). Board objects are ordinary layers with a
`board` entry `get_node` shows (`{type: sticky|shape|connector|label|stamp|ink|mindNode|codeBlock, …}`; a connector may say
`branch: true`), so the usual
commands move, resize, recolour, copy, delete and undo them. On a design file the board commands
refuse; on a board `proto.*`, `dev.*`, `view.prototype` and `view.devMode` refuse. Each of these is
one undo step and returns the ids it made:

- `board.sticky {x, y, text?, color?, author?, parent?}` → `{id, text}`: a sticky note (a square
  frame whose height grows with its note; its text size shrinks as the note gets longer). `color`
  is a board colour (`yellow orange red pink violet blue green gray`) or a hex colour; `author`
  defaults to your name (`pref.userName`, or the one a live session gave you; `false` for none).
- `board.nextSticky {id?, side?: right|below|left|above, edit?}` → `{id, text}`: a sticky of the
  same colour beside the selected (or edited) one; with `edit: true` the app goes on typing in it
  (`Shift+Cmd/Ctrl+Enter` in the app does both). On a shape it does what `board.addConnected` does:
  the next shape, joined to it by a connector (`{id, text, connector}`). On a mind map node it is
  the node's next sibling, as `board.mindMapAdd {relation: sibling}`.
  On a code block it makes the next code block 128 units beside it (`side`, default right), as wide and
  in the same language, not joined (`{id, text, language}`).
- `board.addConnected {id?, side?: right|below|left|above, at?, shape?, edit?}` → `{id, text, connector}`: the
  next sticky or shape of the same kind, size and colour on that side of the selected (or edited)
  one, 80 units away, joined to it by a connector the way the Connector tool makes one; one undo
  step. With `edit: true` the app goes on typing in it (the "+" beside a selected sticky or shape
  in the app does both). `at: [x, y]` (a point of the page) centres it there instead. `shape`
  (`sticky` or a `board.shape` kind) makes that kind instead: a shape after a shape keeps its
  size, a shape after a sticky is a new shape's size (the app's picker on a "+" let go on empty
  board).
- `board.mindMap {x?, y?, text?, children?, parent?, edit?}` → `{id, text, children: [{id, text, connector}]}`:
  a mind map: a first node (`mindNode`, bold 24, no box; `text` defaults to `Topic`, `x`/`y` to the
  view's centre, in the parent's coordinates) with up to 20 `children` (texts; default `Idea 1`, `Idea 2`, `Idea 3`)
  on its right, each joined to it by a curved branch (a connector with `branch: true`: stroke 4,
  `#757575`, round caps). The map lays itself out: children stand in one column 88 units right of
  the widest node of their parent's column, 48 apart, centred on their parent; a node is its text,
  sized to it. One undo step. A map's shape is read from its branches alone: the parent of a node
  is the layer a branch arrives from. After every edit (a command, typing, a gesture, undo, a live
  session's change) a touched map is laid out again from its first node, so moving the first node
  moves the map, a child moved by hand goes back (or swaps with the sibling whose middle it
  passed), and a deleted node's children stay where they are, without their branch.
- `board.mindMapAdd {id?, relation?: child|sibling, side?: right|left|down, text?, edit?}` → `{id, text, connector}`: a node
  of the map that the given (or selected, or edited) one belongs to: a child below its other
  children, or a sibling right after it (the first node has none); the map lays itself out again.
  One undo step. With `edit: true` the app goes on typing in it. A child of the first node goes on
  the side its map grows on (on both sides, the side with fewer children; the right on a tie).
  `side` picks a child's way, as the "+" handles beside a node do: a node's own way, a first node's
  right or left unless its map is an org chart, any way for a first node with no children; another
  way, a `side` that isn't one of those strings, or `side` with `relation: sibling`, is refused.
  `relation: sibling` is what a node's sibling handle runs (under it; right of it in an org chart).
- `board.mindMapLayout {id?, layout: right|left|both|down}` → `{id, layout}`: the sides of its first
  node the map of the given (or selected, or edited) node grows on, or `down` from it as an org chart
  (`id` in the result: the first node). An org chart has a row per level under its parent and
  right-angled lines; turning between columns and rows keeps every node's place among its siblings.
  On both sides the first half of the first node's children (right ones, then left ones, top to
  bottom) go right and the rest left; every node keeps its parent, deeper nodes follow their side,
  and the map lays itself out again. One undo step. The bar over a selected node has it as its
  Layout menu (#2642).
- `board.mindMapOutline {id?}` → `{rows: [{id, depth, text}]}`: the map of the given (or selected,
  or edited) node as an indented list, its first node at depth 0, then every node under it depth
  first, siblings in the map's order (the right side top to bottom, then the left side, then an org
  chart's row left to right). The Outline section of a board's side panel shows it (#2642).
- `board.mindMapMove {id, parent?, index?}` → `{id, parent, index}`: the node (not a first one) and
  everything under it hang from `parent` (a mind map node on the same page, not under it; default
  its own) at `index` among that parent's other children in outline order (default the end),
  growing the way of the sibling it lands next to; the map lays itself out in that order at once.
  One undo step. The outline's Tab, Shift+Tab, Alt+Up, Alt+Down and row drags run it.
- `board.codeBlock {x?, y?, language?, text?, width?, parent?, edit?}` → `{id, text, language}`: a code
  block (`codeBlock` with its `language`): a dark panel holding monospace text (Liberation Mono 16 on a
  24 line where it is embedded or installed). `language` is `bash cpp css go graphql html javascript json
  kotlin plainText python ruby rust sql swift typescript` (default `typescript`); `width` is 210 to 100000
  (default 576); `x`/`y` are its top-left corner, by default the view's centre less half the width and less 64 (half the
  smallest height, 128), so a block of more lines reaches further down. Its height is its lines: 32 + 24 a visual line,
  never under four lines, so only its width can be changed (a set or dragged height is not kept). In its
  text Tab types two spaces, Enter keeps the line's indent, and lists, links and styled ranges do not stick.
  One undo step.
- `board.setLanguage {id?, ids?, language}` → `{ids}`: the language of the given (or selected, or edited)
  code blocks, by id or name (`cpp` or `C++`).
- `board.link {url, x?, y?, parent?}` → `{id, url}`: a link card (`link` with its `url`, one `http` or
  `https` address): a white card holding the address as its title and the site under it, 320 wide,
  centred in the view by default. One undo step.
- `board.linkPreview {id?}` → `{id, title, site, picture}`: reads the card's page and shows the title,
  site name and picture its head names (its sharing tags, else its `<title>`), the picture above the
  title. Only the desktop app reads pages (10 seconds at most, 4 MB at most, no cookies); the browser
  build, scripts without the network and a server with automation roots refuse with a reason and leave the card as it was.
- `board.openLink {id?}` → `{id, url}`: asks the app to open the card's page in the browser.
- `board.shape {shape, x, y, width?, height?, text?, color?, parent?}` → `{id, text}`: a shape with centred,
  wrapping text: `rectangle roundedRectangle ellipse diamond triangle triangleDown parallelogramRight parallelogramLeft trapezoid pentagon hexagon octagon star plus arrowLeft arrowRight chevron speechBubble database queue document multipleDocuments file folder predefinedProcess manualInput internalStorage shield summingJunction or`.
- `board.connector {from, to, fromSide?, toSide?, fromAt?, toAt?, style?: straight|elbow|curved, startCap?, endCap?, label?}`
  → `{id, label?}`: `from`/`to` are layer ids or `{x, y}` page points; sides are `auto` (the side
  facing the other end) or `top right bottom left`; `fromAt`/`toAt` are `[x, y]` fractions of the
  layer's box that put the end on that part of it (it leaves by `side`); caps are stroke caps (default an arrow at the
  end). An elbow goes around the objects it joins when the short way would cross them; a curved
  one leaves and arrives along the sides. The connector re-routes itself whenever what it joins
  moves or resizes, also when someone else in a live session moves it; a deleted end stays where it
  was as a point. `board.label {id, text}` sets its label (empty removes it).
- `board.reattach {id?, end: from|to, target, side?, at?}` → `{id}`: moves one end of a connector
  (default the selected one; its label stands for it) onto `target`, a layer id or an `{x, y}`
  page point where the end stays free. Refused when both ends would be on one layer or the target
  is a connector. Dragging a selected connector's end handle in the app does the same; with Cmd/Ctrl
  held the end goes where the pointer is on the object (`at`, as in `board.connector`). A path
  reshaped by hand goes back to routing itself.
- `board.reshape {id?, portion, x, y}` → `{id}`: moves one portion of a connector's path to that
  page point, as dragging a path handle in the app does: run `portion` of an elbow (a first or last
  run gains an extra run to stay on its end), or a curve's middle (`portion` 0). The sides its ends
  leave by are kept from then on, and the shape travels with what it joins. Refused for a straight
  connector, a portion it doesn't have and a path of more than 64 runs. `board.setStyle {style}`
  keeps the bend in another style: a curve bends through the point halfway along the elbow, an
  elbow runs through the curve's middle, and a straight line keeps it unused until the style bends
  again.
- `board.stamp {x, y, stamp: thumbsUp|heart|plusOne|star|question|check}` → `{id}`: a round badge
  centred there, with your name on it for hover.
- `board.ink {path | points, highlighter?, color?, select? (default true)}` → `{id}`: a marker (or
  wide, see-through highlighter) stroke.
- `board.setColor {ids?, color}`: stickies and shapes take it as their fill, connectors and ink as
  their line, mind map nodes as their text colour (a board colour in its deeper shade).
  `board.setStyle {ids?, shape?, fontSize?, style?: straight|elbow|curved, startCap?,
  endCap?}`: a shape's outline and text size, a connector's routing and arrowheads.
- `board.templates` → `[{id, name, description, width, height}]` lists the built-in templates:
  `retrospective brainstorm weeklyPlanner flowChart kanban`. `board.template {name, x?, y?}` →
  `{name, ids}` places one (its top-left at `x`, `y`; centred in the view without them) as ordinary
  sections, stickies, shapes, connectors and text, selected, in one undo step.
- `board.table {rows?, columns?, cells?, x?, y?}` → `{id, rows, columns, cells}`: a table (default
  3 × 3, at most 50 × 20; `cells` is `[["Name", "Role"], …]` row by row and sets the size when
  `rows`/`columns` are left out). It is an auto layout frame of row frames holding cell frames, each
  with one text layer; `cells` in the answer holds those text layers' ids row by row, so
  `node.set {id, props: {characters}}` changes a cell. A cell's row grows with its text. `board.tableEdit {id?, action: addRow|addColumn|removeRow|removeColumn|resizeColumn|resizeRow,
  index?, size?}` → the same answer: `index` is where the new row or column goes, which one goes or
  which column `resizeColumn` sizes to `size` wide (default the last; the table grows or shrinks
  with it, and each column keeps at least 40), or which row `resizeRow` makes at least `size` tall (the line under it included; it still grows with its text, and keeps at least 41); `id` may be the table or any layer in it. `board.setColor {ids, color}` colours a cell through its text id from `cells`, or every cell through the table's id.
- Tools for `pointer`: `tool.sticky {color?}`, `tool.shape {shape?}`, `tool.connector {style?: straight|elbow|curved}`
  (drag from one object to another), `tool.marker {color?}`, `tool.highlighter {color?}`,
  `tool.pens {save?, tool?, use?, remove?}` (up to three saved Marker or Highlighter inks, kept with the preferences: `save: true` keeps the ink in hand in the next free slot, `save: 1`–`3` into that slot (one in use, which it replaces, or the next free one; the ink another pen keeps is refused), `tool` naming whose ink; `use: n` takes up that pen's tool and ink; `remove: n`; returns `{pens: [{slot, tool, color, weight}], active?}`), `tool.inkLasso` (draw a loop around marker and highlighter strokes to select them, Shift adding to the selection; the Move tool then takes over), `tool.eraser {mode?, size?}` (drag over strokes: `mode: stroke`, the default, takes each stroke it touches whole; `mode: point` cuts only the part under it, `size` small, medium or large; the mode and size stay for the session; returns `{tool, mode, size}`), `tool.stamp {stamp?}`, `tool.mindMap` (a click places a mind map, the first node's text starting
  there, and types in it), `tool.codeBlock` (a click places a code block centred there and types in
  it); Text and Section are the usual tools.

```json
{"command": "file.newBoard", "params": {"name": "Retro"}}
{"command": "board.sticky", "params": {"x": 0, "y": 0, "text": "Went well", "color": "green"}}
{"command": "board.sticky", "params": {"x": 240, "y": 0, "text": "To improve", "color": "pink"}}
{"command": "board.connector", "params": {"from": 2, "to": 4, "style": "elbow", "label": "leads to"}}
{"command": "board.stamp", "params": {"x": 200, "y": 0, "stamp": "plusOne"}}
```

`from` and `to` are the `id`s the two `board.sticky` calls returned (here `{"id": 2, "text": 3}` and
`{"id": 4, "text": 5}` in a new board without an author name; a sticky with its author's name takes
one more id). In a `batch`, step references (`{"from": {"$step": 1}, "to": {"$step": 2}}`, the `id`s steps 1 and 2 returned) avoid counting.

Running a session on a board: a countdown and votes. Both are part of the board, so everyone in a
live session sees the same, and neither is an undo step (undo leaves them as they are). On a
design file they refuse.

- `board.timer {action: start|pause|resume|add|stop, minutes?}` → `{state, left, text, ends}`: one
  countdown per board. `start` takes `minutes` (default 5) and `add` adds them (default 1), from
  one second up to 1440 minutes in all; `pause` keeps the time left, `resume` counts it down again.
  The timer keeps its end time (milliseconds since 1970) or, paused, the time left, and each
  client counts down on its own clock. `board.timerState {}` reads it: `state` is `off`,
  `running`, `paused` or `done` (it ran out: 0:00 until someone stops it), `left` milliseconds,
  `text` as `m:ss` (or `h:mm:ss`).
- `board.vote {action: start|cast|retract|end|clear|delete, …}` → the vote as `board.voteResults` gives
  it. One vote at a time: `start {votes? (per person, 1–99, default 3), on?: all|stickies|selection
  (default all), ids? (with selection; default the selected layers)}` (a vote that ended may be
  replaced; one still running is refused), `cast {id}` puts one of your votes on an object (several
  on the same object are fine; once yours are used up it refuses), `retract {id}` takes one back,
  `end` shows everyone's votes and keeps the results in the file (the last 20 votes'), `clear` takes the vote and its
  results off the board (kept results stay), `delete {index}` removes kept results (0 the oldest). `voter` (any action)
  votes as someone else, for scripts and tests; by default you are your live-session client, or
  your name (`pref.userName`) when the file isn't shared. In the app a click on an object votes
  while a vote runs, and a click on your badge (or an Alt-click) takes the vote back.
- `board.voteResults {voter?}` → `{state: off|running|ended, votesPerPerson, on, by, left, mine:
  [{id, votes}], voters, results?, sessions}` (off: `{state, sessions}`): while it runs you see your own votes only (`mine`, `left`) and
  how many have voted; once it ends `results` lists `[{id, name, votes, rank, voters}]`, most votes
  first (ties share a rank), with `name` the sticky's text or the layer's name and `voters` who
  voted for it: `[{voter, name, votes}]`, `voter` as the ballots key it (a live-session client as
  `peer <id>`, else a name) and `name` what they go by (`null` for someone no longer in the live
  session). `sessions` lists every ended vote's results, newest first:
  `[{index (in the kept results, 0 the oldest; null for a vote that ended before results were kept), onBoard, ended (ms
  since 1970), votesPerPerson, on, by, results}]`. Votes on deleted objects don't count.

```json
{"command": "board.timer", "params": {"action": "start", "minutes": 10}}
{"command": "board.vote", "params": {"action": "start", "votes": 2, "on": "stickies"}}
{"command": "board.vote", "params": {"action": "cast", "id": 2}}
{"command": "board.vote", "params": {"action": "end"}}
{"command": "board.voteResults", "params": {}}
```

### Sections, handoff and arrow keys

`run_command` with `object.wrapInSection {ids?, name?}` (Wrap in new section: layers on the page or
in a section, with some room around them), `section.toggleContents {ids?, hidden?}` (a section
hiding its contents shows only its name and outline; its layers aren't drawn or hit, and the layers
panel dims them), `object.resizeToFit`. A frame or section marked `devStatus: readyForDev` turns
"Changed" (`devChanged: true` in `get_node`) when a layer in it is edited, added or removed;
`dev.resolveChange {ids?, reason?}` returns it to Ready for dev and keeps the reason (`devNote`).
Frames in sections are top-level frames (flows can start there; `proto.flow.add`); a "Navigate to"
whose destination is a section shows the frame of it shown last in the presentation, else its
first.

`transform.nudge {dx, dy}` (arrow keys) moves auto layout children one place instead of nudging:
along the flow, to the previous/next row of a wrapping layout, to the neighbouring grid cell, and,
at the end of a flow or across a row's axis, into the neighbouring nested auto layout frame when the
frame around flows that way (a list of rows: Down moves an item into the row below).

### Keyboard shortcuts

The default shortcuts live in one table (`figcraft_engine::keymap`), grouped like the public shortcut
reference (Essential, Tools, View, Zoom, Text, Shape, Selection, Edit, Transform, Arrange,
Components, Prototype) with the macOS keys and, where they differ, the Windows/Linux keys (for
example Use as mask is ⌃⌘M on macOS and Ctrl+Alt+M elsewhere; Bring to front ⌥⌘] and
Ctrl+Shift+]). `list_commands` reports each command's first key for the platform the server runs
on; `key` resolves keys the way the canvas does. Commands behind keys:

- `object.opacityKeys {digits, ids?}`: the opacity number keys. One digit is tens of percent (`"0"`
  is 100%); two digits are the exact percentage (`"45"` is 45%, `"05"` is 5%), what typing two
  digits in quick succession does on the canvas.
- `view.zoomAt {x, y, out?, width?, height?}`: the zoom tool (hold Z on the canvas; Alt zooms out).
  A point zooms one step in (or out) keeping that page point in place; an area fills the view.
- `view.designPrototype` (`Shift+E`), `view.devMode` (`Shift+D`) and `view.leftSidebar`
  (`Shift+Cmd+\`) switch the right panel's tab or hide the left sidebar in the app (no-ops headless).
- `doc.nextTab` / `doc.previousTab` (`Ctrl+Tab` / `Ctrl+Shift+Tab`): the next or previous open file.
- Board tools (boards only): `tool.sticky` (`Q`), `tool.shape` (`B`), `tool.connector` (`X`),
  `tool.marker` (`M`), `tool.highlighter` (`U`), `tool.eraser` (`E`), `tool.stamp` (`W`), `tool.codeBlock` (`` ` ``), and
  `board.nextSticky` (`Shift+Cmd/Ctrl+Enter`, also while typing in a sticky; on a mind map node it
  makes the node's next sibling) and `board.mindMapAdd` (`Cmd/Ctrl+Enter` on a mind map node, also
  while typing in one). Keys no design-file shortcut uses; on a design file they refuse.
- `view.pan {dx, dy, big?}`: the arrow keys with nothing selected (`key ArrowRight` does the same)
  pan the view by 64 screen pixels a step, 320 with `big` (Shift).
- `view.multiplayerCursors {on?}` (`Alt+Cmd+\`): show or hide others' cursors in a live session.
- `view.outlinesHiddenLayers {on?}` and `view.outlinesObjectBounds {on?}`: what outline mode
  (`view.outlines`, `view.outlinesSelection`) draws besides the shapes: hidden layers, and the box
  of every layer whose outline isn't its box (groups, text, ellipses, vectors). What they draw can
  be clicked (`pointer`) in outline mode. View settings of the file: no undo step.
- `view.panelWidths {left?, right?}`: the app's side panel widths in pixels (kept within their
  limits; without either, both go back to the default). A no-op headless.
- `view.autoHideNavBar {on?}` → `{on}`: the app's icon bar at the window's edge hides, and shows
  over the layers panel while the pointer is at that edge. A preference, kept for the next start;
  headless it only sets the preference.
- `component.hideWhenPublishing {ids?, on?}`: keep components or sets (those `ids`, or the layers
  given, are or are in; default the selection) out of the library the file publishes, or let them
  back in (`on: false`; without `on` it toggles). The sign of it is the name: hiding puts a `.`
  before it, showing takes the leading `.` and `_` away. Returns `{ids, hidden}`; one undo step.
- New files and pages: `file.new` gives its page the colour `#F5F5F5`. Only the app with its dark
  theme showing makes it `#1E1E1E`; headless sessions (the CLI, this server) have no theme.
  `page.add` gives the new page the current page's colour, wherever it runs. Text made with `text.create` or `node.create` is black whatever the page here; in the
  app (the control channel, `--attach`) it is white on a dark page unless `props` name a `fill`,
  as the Text tool (`pointer` with `tool.text`) makes it everywhere.
- `transform.rotationOrigin {on?}` (`Alt+R`): show or hide the selection's rotation origin handle
  (toggles without `on`); `transform.setRotationOrigin {x, y}` moves the origin (page coordinates),
  `{reset: true}` puts it back at the centre. Both return `{editing, moved, x, y}`. The corner
  rotation handles, a `rotation` set through `node.set` on the selection, Rotate 90°/180° and
  `transform.rotate` without `cx`/`cy` turn about it. It belongs to the selection, follows the layers
  as they move and turn, and is dropped when the selection changes; it isn't saved.
- `tool.place {tool?, x?, y?}`: what Enter does with a shape or frame tool chosen (`key Enter` does
  the same): makes what a click with the tool makes (100×100; lines 100 long; sections 400×300)
  centred on `x`, `y` (default the middle of the view), selects it and returns `{ids}`. One undo step.
- `text.listIndent` / `text.listOutdent` (`Cmd+]` / `Cmd+[` while editing text): the selected list
  items a level deeper or out, like Tab and Shift+Tab.
- `view.nextRegion` / `view.previousRegion` (`F6` / `Shift+F6`, live while editing text too): move
  the keyboard between the app's regions (toolbar, layers, canvas, properties). In the app, Tab and
  Shift+Tab then move between the region's controls, Enter or Space activate one, the arrows move
  along the toolbar and through the layer rows, and Escape returns to the canvas (no-ops headless).
- `object.rename {ids?}` without a `name` (`Cmd+R`, or `F2`): rename the layer inline in the app's
  layers panel, also from a layer row that has the keyboard; when the rename ends the row gets the
  keyboard back (Escape cancels it there). With several layers it opens the Rename layers dialog.
  Headless it changes nothing and leaves no undo step.
- `object.batchRename {ids?, find?, regex?, replace?, name?, start?}`: rename several layers in one
  step. `find` (plain text, or a regular expression with `regex: true`) has each match replaced by
  `replace`; `name` renames the whole name. Both take codes: `$&` the current name (the match when
  matching), `` $` `` and `$'` the text before and after the match, `$1`…`$9` groups, `$n` a number
  counting up from `start` (default 1), `$N` one counting down to it, `$nnn` padded to three digits,
  `$$` a dollar sign. Layers are numbered in stacking order, bottom first. Returns `{names}`.
- Pages: `page.add {name?}` (a name starting with `-` adds a divider: an empty page shown as a line
  in the pages list, never opened and holding no layers), `page.list` (each page's `divider`),
  `page.rename`, `page.move {id, index}`, `page.duplicate` ("Copy of …", after its source, with its colour,
  flows (starting at the copied frames), prototype settings and guides),
  `page.delete` (the last page that isn't a divider stays), `page.setOpening {id?}` (the page the
  file opens on for everyone who opens or joins it, the current page when none is named, a divider
  refused: a document change, so it syncs in a live session and undoes, #1817; the choice is saved
  with the file and opens it for everyone, whichever page the saver was on).
- `component.list`: each component's `folder` (the Assets panel's folders: its page, the frames
  holding it, then its name's slash parts) and `label` (the name on its tile).
- `view.contextMenu` (`Shift+F10`): the selection's context menu, at its layer row when the layers
  panel has the keyboard (after F6 or a click on a row), else on the canvas below the selection; the
  menu takes the keyboard and gives it back when it closes (no-op headless).
- `select.area {x, y, width, height, add?, deep?}`: select what a marquee from `x, y` over that box
  (page units) would: the top-level layers it touches (a rotated shape by its outline); an empty
  frame on touch; any other frame or section only when the box covers it, otherwise the layers in it
  the box touches, except that once the box takes a frame whole, a partly covered frame comes whole
  too, and the frame the box starts in is selected only then (when the box also takes another
  top-level frame); `add` toggles like a Shift marquee, `deep` takes the layers
  wholly inside the box, nested ones too, like Cmd/Ctrl. Returns `{selection}`. Without a box (`F8` in the app) it draws one for the
  keyboard around the selection (or in the middle of the view): the arrows move it, Shift+arrows
  move its far corner (10 screen pixels a press), Enter selects (Shift+Enter adds, Cmd/Ctrl+Enter
  nested layers), Escape or a click drops it.
- `pref.wheelStepsFields {on?}`: the scroll wheel over the number field that has the keyboard steps
  its value as the arrow keys do (up adds, Shift the big step; a trackpad steps every 24 points);
  off by default, when the wheel only scrolls the panels. A field without the keyboard never takes
  the wheel (#286).
- `pref.liveDrag {on?}`: Redraw layers while dragging (on by default; Shift+Cmd/Ctrl+D in the
  app). Off, a move leaves the layers where they were on the canvas and moves only their selection
  outline, asking for no render until the release, when they are drawn at their new place; the
  document itself moves as before, so `node.get` and the result of a scripted drag are unchanged
  (#1569). Returns `{on}`.
- `pref.reduceMotion {on?}`: reduced motion (the interface's own animations off; the system's
  accessibility setting turns it on too). Prototype transitions still play.
- `pref.uiScale {scale?}`: how large the whole interface is drawn, relative to the system's display
  scale: 1 (the default) is the system's own size on every screen, 1.25 means 125 %, not 125; from
  0.75 to 3 (outside the range it stops at the nearest end; `"auto"` is 1). Omit `scale` to read it.
  The canvas zoom is separate. A window too small for a size above 100 % draws a smaller one until
  it is larger; the choice is kept. In the browser the interface always follows the browser's zoom.
- `pref.shortcut {id, keys?, reset?, replace?}`: a command's own keys (#2036), kept in the
  preferences: `keys` (`["Shift+Cmd+L"]`, the keymap's notation, Cmd being Ctrl on Windows and
  Linux; at most 4; `[]` for none) replace its default keys on every platform, and a command with
  no default key can get one; `reset: true` gives back the defaults. A key another command has is
  refused, the error naming that command, unless `replace: true` takes it from it. Escape, Tab, and
  the arrows, Space, Enter and digits without Cmd, Ctrl or Alt stay with the canvas and the panels.
  Returns `{id, keys, shown, default, custom}`; with neither `keys` nor `reset` it just reads them.
  Menus, tooltips, the Actions palette, the canvas, the control channel's `key` and MCP `key` use the
  new keys at once. `pref.shortcutsReset {}` puts every command's defaults back (`{reset}`: how many
  had their own).
- `pref.autoSave {on?}`: files that have a path save themselves a few seconds after they change
  (on by default; a stored choice stays; without `on` it returns `{on}` and changes nothing; the
  desktop app's timer does it, so scripts still call `file.save`).
- `pref.startOnHome {on?}`: the desktop app starts on the Home screen instead of reopening the
  windows and tabs open when it last quit (off by default; with nothing to reopen it starts on the
  Home screen too; files named on the command line still open, and with nothing open `--control`
  starts in a new file, so control callers have a document). The Home screen then offers Restore
  last session.
- `session.restore {session?}`: opens the windows and tabs the desktop app was left with again. Without
  `session` it restores the last run's session when this run started without it (else the one kept
  with the preferences); with one, `{windows: [{tabs: [{path, branch?} | {server, file}, page?,
  view?: [cx, cy, zoom]], front?, rect?, maximized?, fullscreen?}]}`, those tabs open in that order
  with their page and view. Returns `{windows, opened, joining (your online files on their way from
  their servers), missing (names of files that are gone)}`; a file open already is used as it is.
  Headless there are no windows and no preferences file, so pass `session`: every window's tabs open
  in the one session, and the first window's front tab is the active document. Attached,
  `inspect_ui` reports the kept session as `session.saved`.
- `pref.language {language: system|en|bs|cs|ru|es|es-419|fr|de|pt-BR|ja|ka|ko|sv|vi|zh-Hans|zh-Hant|…}`: the app's interface language, applied live ("system":
  the OS or browser language; a language without a catalog shows English). Command ids, labels and
  every result stay English.

### Editing vectors

`vector.create {path | points}` makes the layer's box from the geometry; `width`/`height` scale
the geometry to the size asked for (with both, each side independently; with one, the other keeps
its proportion). A path or point set that draws nothing is refused instead of making an invisible
0×0 layer, as is a size on an axis the geometry has none of (except 0, such as a horizontal line's
height) and a size of 0 or less on an axis it has, which would flatten it.

`node.set {path}` (or `set_properties`) replaces a vector's geometry with new SVG path data and
keeps the layer: its id, name, place in the layer list, paints, effects, styles, variable bindings
and constraints. The path is read as `vector.create` reads it, and `width`/`height` in the same call
scale it the same way. The path's own box goes at the layer's current x/y (rotation and flips
stay); with `x`/`y` in the same call it goes at `x` + its left edge and `y` + its top, as
`vector.create` places it. Points' own settings (per-point corner radius, caps, joins) go with the
old geometry. On several layers, layers that aren't vectors are skipped with a warning; on a
single one, or when none is a vector, the call is refused (convert shapes with
`vector.edit.begin` or Flatten first). A layer inside an instance is refused too: its geometry
comes from its main component, so edit that or detach the instance. Undo brings the old path back.

Vector edit mode is driven with `run_command` (or `pointer`/`key` for gestures):
`vector.edit.begin {id? | ids?}` (default the selection; converts shapes to vectors; several layers
are edited at once, the first active; `key` Enter with shapes selected does the same),
`vector.edit.state` (page-space overlay of the active layer, its local network, each point's handle
mirroring, the width points, `layers` (every edited layer, the active first), `others` (the other
layers' selected points and segments) and `handles` (the selected Bezier handles as
`[segment, start]`)), `vector.edit.tool {tool: move|pen|bend|paint|lasso|cut|eraser|width}`,
`vector.edit.select {vertices?, segments?, handles?: [[segment, start], ...], id? (an edited layer,
made active), add?}`, `vector.edit.selectAll` (every edited layer's points), `vector.edit.moveVertices`,
`vector.edit.nudge`, `vector.edit.position {x?, y?}`, `vector.edit.setHandle`, `vector.edit.mirroring
{mode: none|angle|angleAndLength}`, `vector.edit.smooth {smooth?}`, `vector.edit.bend`,
`vector.edit.addVertex`, `vector.edit.connect {a, b}`, `vector.edit.pen {x, y, dx?, dy?}` (continues
from the pen's open end; clicking a point connects or branches), `vector.edit.penEnd`,
`vector.edit.paint {x, y} | {points}` (paint bucket: fills or unfills the closed area under a page
point; with `points`, the areas under the rest go the way the first went, like a drag), `fill.set`,
`fill.add`, `fill.remove`, `fill.move` and `fill.paste` on the edited layer while regions are
selected (`vector.edit.select {regions}`), which edit those regions' own fills and leave the
layer's (`regions: [index, ...]` names them on any vector layer; `fill.copy` copies the selected
regions' paint),
`vector.edit.cut {segment, t} | {vertex} | {from: [x, y], to: [x, y]}` (the last cuts every path the
page line crosses; parts that come apart move to layers of their own above, listed in `layers`),
`vector.edit.erase {points, radius?}` (the eraser),
`vector.edit.lasso {points}`, `vector.edit.delete`,
`vector.deleteHeal`, `vector.join` / `vector.smoothJoin` (join the selected points while editing),
`vector.edit.cornerRadius` (rounds the selected sharp points, next to straight or curved segments: a
curve is cut where the arc meets it and keeps the rest of its shape; drawn and exported;
`node.set {cornerRadius}` on a vector rounds every point, and on a boolean group every sharp corner of its result, while its layers keep their own radius), `vector.edit.strokeCap {cap, vertices?}`
and `vector.edit.strokeJoin {join, vertices?}` (the stroke's cap where it ends at these points and
its join where it turns there, `null` for the layer's; drawn, exported and outlined),
`vector.edit.moveHandles {dx, dy, handles?}` (moves the selected handles by a page offset),
`vector.edit.end`. Point indices refer to `network.vertices` in `vector.edit.state`; local
coordinates are the layer's own.

Several layers at once: with more than one layer in edit mode, a press on another layer's point,
handle or segment makes it the active layer; Shift-click and marquee or lasso select points in any of
them; dragging a selected point, the arrows, Delete, `vector.edit.nudge`, `vector.edit.moveVertices`,
`vector.edit.delete`, `vector.deleteHeal`, `vector.edit.mirroring`, `vector.edit.smooth`,
`vector.edit.cornerRadius`, `vector.edit.strokeCap` and `vector.edit.strokeJoin` reach every layer's
selected points in one undo step (a `vertices` list names points of the active layer only). The pen,
bend, paint bucket, cut, eraser, join, position and the transform box work in the active layer; the
box hides while points are selected in more than one layer. Shift-click Bezier handles to select
several; dragging one drags them all.

The Pen tool outside edit mode: clicking the path's first point closes it; clicking another of its
own points (not the last) connects there and ends the path; with an open vector selected, a click on
one of its end points continues that path in edit mode.
`vector.deleteHeal` fits the healed curve through where the deleted point was, keeping the
neighbours' tangents. With `pointer`, the Paint bucket and Cut tools also drag (across areas to
paint, across paths to divide), one undo step each; `shift` on a selected point at a corner of the
points' box takes it out of the selection on a click and scales in proportion on a drag.

The selected points' transform box: `vector.edit.bounds` (`{x, y, width, height, corners,
points}`: the box in the vector's axes, `x`/`y` in the parent's coordinates like the Position
fields), `vector.edit.resize {width?, height?, center?}` (keeps the top-left unless `center`),
`vector.edit.rotate {angle, cx?, cy?}` (degrees counter-clockwise about the box centre or a page
pivot), `vector.edit.transform {matrix: [a, b, c, d, e, f], vertices?}` (any page-space affine).
While points are selected, `object.flipH` / `object.flipV` and the 90°/180° rotations act on them.
On the canvas (`pointer`), dragging points, handles and pen clicks snap to other points and segment
midpoints (this vector's and other vectors'), the usual layer targets and the pixel grid; `cmd`
held while dragging turns the object snapping off.

Dash caps: `node.set {dashCap}` takes `none`, `round` or `square` for both ends of every dash of a
dashed stroke, and `null` clears it (dashes then take `startCap` and `endCap`, the default).

Variable width strokes: `stroke.widthProfile {ids?, preset?: uniform|wedge|taper|eye|rounded|pinch,
points?: [[t, scale], ...]}` (also `node.set {widthProfile}`; `t` runs 0–1 along each subpath by
length, `scale` multiplies the stroke weight, widths in between are interpolated smoothly; no
preset or points = uniform). While editing, the Variable width tool (`width`, ⇧W) drags width
points: `vector.edit.widthPoint {t, width? (px) | scale?}` adds one, `{index, t?, width? | scale?}`
moves or resizes it, `{action: "remove", index}` deletes it. Rendering, PNG/SVG/PDF export and
`vector.outlineStroke` follow the profile.

One-sided widths: a width point can be wider on one side of the path than the other (left and
right looking along the path, y down). Points are `[t, left, right]` (or `{t, left, right}`) where
each side's scale is what `scale` would be with both sides that wide, so `[t, s]` equals
`[t, s, s]`; `get_node` reports one-sided points that way. `vector.edit.widthPoint {index, side:
left|right, width? | scale?}` changes one side (`width`: the distance from the centre line to that
edge; with `t` it adds a point keeping the other side as it is); a width without `side` makes the
point symmetric again. With `pointer`, `alt: true` while dragging a handle (or the path) changes
that side only; `vector.edit.state` lists `widthPoints` with both handle positions (`sides`:
right, left) and `oneSided`.

### Prototypes

Interactions are `proto.interaction.add` / `set` / `remove` / `clear` (a navigate action can keep
the scroll position with `preserveScroll: true`; `{type: "scrollTo", dest, offset?: [x, y]}` stops
the layer that far from the top-left of the innermost frame scrolling it, e.g. below a fixed
header; `delayMs` makes a mouse enter, leave, down or up trigger wait before it acts;
`{type: "openOverlay", dest, position: "manual", offset?: [x, y]}` puts the overlay that far from
the top-left of the layer that opens it, and right below that layer without an offset;
`anchor: "triggerInside" | "triggerOutside"` measures any other position on the layer that opens
the overlay instead of the screen, so `{position: "bottomLeft", anchor: "triggerOutside"}` opens a
dropdown right under its button, left edges lined up; Figma has no such setting, and `.fig` export
writes it as a manual offset). A key trigger takes a key or a combination (`{type: "keyPress", key: "Shift+K"}`; Ctrl,
Alt, Shift and Cmd, all held and no others) or a controller button (`key: "Gamepad A"`; `Gamepad`
followed by `A`, `B`, `X`, `Y`, `LB`, `RB`, `LT`, `RT`, `View`, `Menu`, `LS`, `RS`, `Up`, `Down`,
`Left`, `Right` or `Home`: the standard layout, face buttons by position), which the player reads
from controllers on Windows and in the browser and which the control channel presses with
`ui.input {events: [{gamepad: "A"}]}`. Widgets react to clicks in the player, on its own copy of
the file (see [plugins.md](plugins.md)). In the player, an "on drag" trigger with a move, push
or slide animation starts only for a drag that way, and the animation follows the pointer until it
lets go; spring easings play until they settle (their duration follows from the spring, not
`durationMs`); an overlay's after-delay timer starts when it opens; instances of a component play
the interactions on the variant they show unless they have their own for that trigger; fixed
layers draw above the content scrolling under them. Variable actions: `{type: "setVariable",
variable, value}` sets a value, or with `expr` an expression computed when it runs;
`{type: "setVariableMode", collection, mode}` switches a collection's mode for the prototype (ids or
names; modes chosen on layers inside the screen still win); `{type: "conditional", blocks:
[{condition?, actions}]}` runs the first block whose condition holds (a block without one is the
"else"). Expressions are `{value: {type: number|string|boolean|color|alias, value}}` (`alias` reads
a variable) or `{op: {op, args}}` with `add` (text joins when a string is involved), `subtract`,
`multiply`, `divide`, `equals`, `notEqual`, `less`, `lessOrEqual`, `greater`, `greaterOrEqual`,
`and`, `or`, `not` and `negate`; `{inMode: {variable, mode}}` reads a variable's value in one mode
of its collection whichever mode is chosen, and `{mode: {collection}}` gives the name of the mode a
collection is in where the interaction runs (as text; it follows set variable mode actions).
Variables, collections and modes may be given by name; they are stored by id.
`proto.evaluate {expression | expr, id?}` computes an expression without changing anything, with
variables in the modes where layer `id`'s interaction would run (default: the default modes) →
`{value, type, text}`; it fails with what's wrong, like the interaction commands. Expressions can also
be written as text: `expression: "count + 1"`
on a set variable action, or `expression: "count >= 3 and not done"` on a conditional block, in
place of `expr` / `condition` (variables by name, `{name}` for any name; numbers, `"text"`,
`true` / `false`, `#RRGGBB`; `or` / `||`, `and` / `&&`, `not` / `!`, `==` (or `=`), `!=`, `<`,
`<=`, `>`, `>=`, `+` (joins text), `-`, `*`, `/` and brackets; `accent[Dark]` for a variable's
value in a mode, `mode(Theme) == "Dark"` for a collection's current mode, names with brackets or
spaces at their ends in quotes). Text expressions are checked: a
condition must give true or false and a set variable's expression a value the variable can hold,
otherwise the command fails with what's wrong (`Something is missing at the end`, `No variable
\`x\``, `Can't compare a number with text`). Single actions, also inside conditionals, are edited
with `proto.action.add {id?, index, path?, action}` (→ `{path}`), `proto.action.set {index, path,
action}`, `proto.action.remove {index, path}` and `proto.action.move {index, path, to}`, where
`index` is the interaction and `path` the action: `[i]` the interaction's action `i`, `[i, b, j]`
action `j` of block `b` of the conditional action `i`, and so on (for `add`, where it goes:
`[i, b, n]` appends to a block with `n` actions; default: after the last action). A conditional's
blocks: `proto.conditional.addBlock {index, path, else?, expression? | condition?}` adds an else if
(before the else; by default the first boolean variable equal to its value) or with `else: true`
the else, `proto.conditional.setCondition {index, path, block, expression | condition}` and
`proto.conditional.removeBlock {index, path, block}` (removing the if when only an else is left
removes the whole conditional). Every one is an undo step and applies to all `ids` given (layers
with the same interactions). Flows `proto.flow.add` / `rename` / `remove`,
and the device, its rotation and the background `proto.settings {device?, background?,
rotation?, color?, width?, height?, responsive?}` (`None`, `iPhone 16`, `iPhone 16 Pro Max`,
`Android Compact`, `iPad mini`, `MacBook Air`, `Desktop` or `Custom size`, in any case; another
name is an error that lists the devices, and nothing changes; `rotation` `portrait` or
`landscape`, which turns phones and tablets; `color` one of the device's colours by name, e.g.
`Black`, `White`, `Pink`, `Teal`, `Blue` for the iPhone 16 (an error lists them), `""` for the
default; `width` / `height` set the custom size's screen, 1–10000 points, and pick `Custom size`,
which is a bare screen without a body). Every call answers the page's settings as they are after
it, so `proto.settings {}` reads them: `{device, background, rotation, color (the colour shown, null
without a body), screen ({width, height} as presented, null without a device), customSize,
responsive}`. On a device the presented frame is sized to the device's
screen: a frame bigger than the screen scrolls through its whole size whatever its `overflow`, content
past the frame's own edges scrolls only as its `overflow` allows (else it's clipped), and `fixed`
layers stay on screen (pinned to the edges their constraints name). With `responsive: true` (saved
in the file) the presented frame is instead resized to the device's screen, or without a device to
the presenter's window at 100%, and its constraints and auto layout respond as when it is resized
in the editor (an axis it hugs keeps hugging its content); the file's frames don't change. `proto.present {start?, link?}` plays the prototype full-window (`link`: a prototype link, `figcraft://present/<frame id>`, as `proto.link {start?}` gives it and Cmd/Ctrl+L in the presenter copies it) and `proto.preview
{start?, window?}` in a resizable pane over the canvas that follows edits live (`window: true`, or
the pane's pop-out button, shows it in an OS window of its own that can go on another screen;
closing that window puts it back over the canvas; the browser build keeps it in the page); `proto.closePreview` closes
it. `proto.presentOptions {scale?, deviceFrame?, hotspotHints?, inspect?, hideUi?}` sets how the
full-window presenter sizes the prototype (`fit` scales it down to fit, `fitWidth` fills the width,
`fill` covers the window, `actual` shows it at 100%; what overflows pans), whether it draws the
device, whether a click where nothing reacts briefly flashes the screen's hotspots (the layers with
interactions, on by default; also in the presenter's Options menu) and whether its Inspect panel
shows the size, colours and typography of the layer under the pointer (also the Inspect button in
its bar); the options are kept for later presentations (in the presenter Z cycles them and R
restarts). An Open link to an `http` or `https` address first shows a notice that the link leaves
the prototype, with Open link, Cancel and "Don't show this again" (an `openUrl` action with
`openInNewTab: false` then opens in the web build's own tab, leaving the prototype; the desktop app
opens the browser either way); `proto.linkNotice {show?}`
turns the notice on (the default) or off, kept with the desktop app's preferences (the web build
keeps it until the page reloads). The player's state is
in `inspect_ui` (`presenter`, `preview`: screen, scroll, `scale`, `zoom`, `pan`, the screen's
`hotspots` and whether they are flashing, the `inspected` layer) when attached, and
`ui.set {presentScroll: [x, y]}` scrolls its screen (see [control-protocol.md](control-protocol.md)).
The presenter's Options menu offers Responsive next to the size options (without a device) or
Responsive / Fixed size (on one), the same `proto.settings {responsive}`; its flow picker lists each
flow with its description.

### Local libraries

A `.figcraft` file can be published as a library and used from other files (library files here;
libraries kept on a `figcraft-server` for a team: [Team libraries](#team-libraries); the browser
build has no file system, so there the commands that read library files return an error).

- **Publish** (in the library file): `library.publish {description?, include?, exclude?}` publishes
  the file's components, component sets, styles and variable collections as a new version (by
  default everything except names starting with `.` or `_`, or what the last publish offered;
  `include`/`exclude` take component ids and style or collection ids or names). An `include` that
  leaves out an asset the last version offered is refused, naming it, unless `exclude` names it too:
  `exclude` is how an asset stops being offered. A collection comes
  with its variables (values per mode, aliases, scopes), except those hidden from publishing
  (`variable.update {variable, hiddenFromPublishing: true}`). Components, styles and variables that
  published assets use (a component's bound variables, a variable's alias targets) come along,
  unoffered. Each asset keeps the version it last changed in; publishing with no changes is refused.
  Save the file (`file.save`) so other files see the new version.
- **Enable**: `library.add {path}` / `library.remove {id}` (id, name or path) / `library.list
  {assets?}` (versions, pending updates, errors; with `assets: true` each library's components,
  styles, variable collections (with their modes) and variables, and what this file can publish). Libraries are read read-only with size limits, and read
  again when the file changes.
- **Use**: `library.place {library, component, x?, y?}` (a component, set or variant by id or name;
  page point, default the view's centre) copies the component, with the components and styles it
  uses, into the file as a read-only main component and places an instance; `library.import
  {library, component}` only copies it (then `instance.create`, `instance.swap`…);
  `library.swapAt {library, component, x, y}` copies it and swaps the instance at that page point to
  it (as `instance.swapAt`, below).
  `library.applyStyle {library, style, ids?, target?}` copies a style in (linked, read-only) and
  applies it. Instances of library components behave like any instance: overrides, properties,
  variants, swap, reset, detach. Library components keep their variable bindings and explicit modes
  (bound to copies of the library's variables).
- **Library variables**: `library.bindVariable {library, variable, field, ids?}` copies a published
  variable in (linked, read-only, with the variables it aliases and its collection) and binds it
  like `variable.bind`; `library.aliasVariable {library, alias, variable, mode?}` makes a local
  variable's value an alias of a library variable; `library.setVariableMode {library, collection,
  mode, ids?}` sets a library collection's mode on frames (the page when no ids are given; the
Design panel's Variable modes section lists enabled libraries' collections under the library's
name and sets them this way);
  `library.importVariable {library, variable}` only copies it (then `variable.bind`, `variable.set
  {value: {alias}}`). The copies render without the library file. Editing the copies (library
  components, styles, variables or collections) is refused; edit the library file and publish.
- **Extended collections**: `library.extendCollection {library, collection, name?}` → `{id}` makes
  a collection of this file (default name "<name> (extended)") with the library collection's modes
  and one inheriting variable per variable of it. `variable.set` on an inheriting variable
  overrides its value in that mode (the variable lists it in `overrides`);
  `variable.resetOverride {variable, mode?}` goes back to the inherited value (every mode when
  `mode` is left out). Variables of its own come from `variable.create`. Modes, and the names of
  inheriting variables, come from the library collection (renaming, adding or deleting them is
  refused); accepting library updates brings new values (overrides stay), renames and new
  variables. A variable the library adds to the extended collection is an update of its own
  (`library.updates` lists it without an `id`, it has no copy yet). A library collection that is
  itself an extended collection can be extended again: the chain follows as each file accepts
  its library's updates. A collection of this file extends too:
  `variable.extendCollection {collection, name?}` → `{id}` does the same with a collection of this
  file (an extended one included), and the extension follows its edits at once (values, new
  variables and modes, renames). The Variables editor offers Extend collection on a collection's
  row (this file's or a library's) and marks overridden values, with a reset button.
- **Update**: `library.updates` lists the components, styles, variable collections and variables
  with a newer published version; `library.acceptUpdates {ids? (library ids)}` pulls them in,
  keeping instance overrides; bound layers, aliases and explicit modes follow the updated values.
- **Paste between files**: instances copied from another open file (`edit.copy` there, `edit.paste`
  here) follow their mains: library components join (or bring along) this file's copies of the
  same library, components the other file publishes as a library are used from it (and that
  library is enabled when the other file is saved), and other mains stay behind: the instance shows
  a missing main (`component.restoreMain` makes it a main here).
  A main component copied from a file that publishes it as a library pastes as an instance of
  it from that library (enabled the same way); a main that library doesn't offer pastes as a copy.

### Team libraries

A file kept on a `figcraft-server` ([`server.md`](server.md#team-libraries)) can hold a library that
other files use through one of its share links. Each call waits for the server (a few seconds at
most when it can't be reached).

- `library.publishToServer {server?, key?, description?, include?, exclude?}` publishes the active
  document's library as the next version of the one the server keeps under the file (selection and
  per-asset versions as `library.publish`, following the server's version): `server` is an edit
  link of the file, or omit it while the document is in a live session on a server with edit
  access; with the server's address and key (`ws://host:47900/?key=…`, or `key`) the document is
  kept there as a new file first and the result has its `file`, `edit` and `view` links. A view
  link is refused. The document itself doesn't change (nothing to undo).
- `library.add {path: <share link>}` enables it (a view link is enough; the file's team-list link,
  `figcraft://join?…&file=…&team=1`, works too: the server is asked for the file's link each time,
  so the document keeps no token, #2434); then `library.place`,
  `library.applyStyle`, `library.bindVariable`… work as for library files. `library.list` and
  `library.updates` ask the server for a newer version first (`"server": true` in the listing);
  `library.acceptUpdates` takes it, overrides kept. The app's own background checks ask only about
  team libraries added (`library.add`) or checked (`library.check {library?}`) on this computer,
  so opening a file that names another one contacts nothing (#1097).
- `library.usage {library?, days?}` → `{id, name, assetsKnown, assetActionsKnown, styles [{id, name, type, layers, files, insertions, detachments}], variables [{id, name, collection, layers, files, insertions, detachments}], instances, detached, detachesKnown, days,
  insertions, detachments, actionsKnown, weeks: [{week, insertions, detachments}], files: [{name,
  updated, instances, detached}], components: [{id, name, instances, files, detached, insertions,
  detachments}]}`: what the files using it reported (each fetch reports the asking document's name
  and its instances per component; then its detached and inserted instances per component;
  `detached` adds up every detach, `detachesKnown` is false from a server that doesn't keep them).
  `insertions` and `detachments` count the weeks that overlap the last `days` (1–365, default 30;
  `week` is the week's Monday, seconds since 1970 UTC, and a week is listed only when something
  happened in it); an insertion is an instance placed, pasted or duplicated, not one nested in
  another instance. `actionsKnown` is false from a server that doesn't keep weeks. `library` is an
  enabled team library; omit it for the active document's own library on its server.
- `library.swap {from, to}` (any two enabled libraries, files or team) re-points every instance,
  style and variable copied from `from` to the published asset of the same name in `to` (variants
  by name in their set, styles by name and type, variables by collection, name and type, modes by
  name), keeping overrides; one undo step → `{components, styles, variables, unmatched: [names
  still from `from`, including this file's collections that extend one of its collections],
  dropped: [`from`'s copies nothing used before the swap, which it removed rather than moved: a
  component imported but not placed, or whose instances were deleted; a variable imported but not
  bound], removed (nothing of `from` was left, so it was removed)}`.
- `library.relink {library? (an enabled library; all of them when omitted)}` links the frames a REST
  import made of instances of library components: each keeps its component's library key, and
  becomes an instance of the component with that key in the library (published from a REST import
  of the library file, which keeps its mains' keys), copied in; overrides are found by comparing
  values, and the instance's text and boolean values come back as property values (read from the
  frame's layers, so an edit made after the import stays). One undo step → `{linked, unlinked,
  skipped: [{id, name, error}] (libraries that couldn't be read)}`; `unlinked` counts the frames
  still waiting once the libraries it ran on are done, so with one library named it includes frames
  another enabled library has. Refused while no library is enabled. A build pipeline does it in one step:
  `figcraft-cli run relink.json --in screen.json --out screen.figcraft`, the script holding a
  `library.add {path}` step and a `library.relink` step.

### Overrides and variants

- **What an instance overrides** (`node.set` / `text.set` on its layers; `get_node` lists
  `overrides`): fills, strokes, effects, opacity, visibility, layer names, corner radius, text
  content and text properties (font, size, spacing, resizing, lists…), auto layout padding, gap and
  alignment, layout grids, export settings, prototype interactions, a layer's position, rotation and size
  (`x`, `y`, `width`, `height`) and its `constraints`; nested instances swap
  (`component`) and take property values (`props`). Each stays when the main changes that property
  and goes with `component.resetOverride {id, group}` or `component.resetInstance`.
- **What it doesn't**: a layer's resizing (hug / fill / min / max), the auto layout direction and other auto layout settings,
  and adding, removing or reordering layers (outside slots) are refused (nothing changes); resize
  the instance itself or edit the main.
- **Resizing an instance** (`node.set` width/height, or dragging a handle): layers follow their
  constraints from the main's size. When the main is icon-like (no text and no auto layout
  anywhere inside), layers that keep the default left/top constraints scale with the instance
  instead, so a resized icon draws smaller or larger as a whole (a non-square resize stretches it);
  layers with constraints of their own keep them. Other instances behave as before.
- **Resetting**: `component.resetInstance {ids?, size?}` and `instance.resetOverrides {ids?}` (the
  same with `size: true`) clear every layer override (also geometry and constraints) and property
  values; with `size` the instance also returns to its main's size.
- **Swapping at a point**: `instance.swapAt` keeps the instance's size and, by default, only text
  overrides; `keepOverrides: true` keeps every override of layers whose names match (e.g. stroke
  colours of a vector inside an icon instance).
- **Frames in auto layout**: `node.create {type: "frame", parent: <auto layout frame>}` without a
  `fill` has no fill (top-level frames keep the white default).

- **Variants**: `instance.setProperties {ids?, properties}` switching variants keeps an override
  where the layer's name path matches and both variants had the same value for that property;
  text layers keep all theirs, and a text layer the other variant nests elsewhere is matched by
  its name when one layer on each side has it. The default variant (`instance.create` with a set, the Assets
  thumbnail) is the one in the set's top-left corner; `component.editProperty {name, default}`
  moves the chosen variant there, `{name, index}` reorders variant properties (the variants'
  names follow). `component.properties` on a set reports `conflicts`: variants sharing one
  combination of values.
- **Boolean properties**: on the main component, a boolean property's value is the visibility of
  the layers bound to it. `component.addProperty {type: "boolean", default, layer}`,
  `component.bindProperty {field: "visible"}` and `component.editProperty {name, default}` show or
  hide the main's bound layers to match the default (without `default`, `addProperty` takes the
  bound layer's visibility). Showing or hiding a bound layer on the main sets the default, and the
  property's other bound layers (in every variant of a set) follow. New instances start from the
  default; existing instances keep the values they have. Files open as saved: a main whose bound
  layer disagrees with the default stays that way until one of them is edited.
- **Text and instance swap properties**: on the main component, the value is the text of the bound
  layer, or the component its bound nested instance shows. A new instance starts from what its
  main shows (for a variant, that variant's own layer; text a variable sets starts from the
  default). Editing that text (`node.set {characters}`, typing) or swapping that instance
  (`instance.swap`) on a lone main sets the default. In a set, the variants share the default but
  each can show its own value, so editing one variant changes neither the default nor the other
  variants. `component.editProperty {name, default}` puts the new default in the main's bound
  layers: every one on a lone main, and in a set those that showed the old default. Existing
  instances keep the values they have; an edit inside an instance is that instance's value.
- `component.pushChanges {id?}` copies the instance's overrides into its main (from a layer of a
  nested instance too: always into the outer instance's main).

### Swapping instances

- `instance.swap {ids?, component}` shows another component in the instances (overrides on layers
  with matching names stay; property values with the same names too). Nested instances can be
  swapped on their own (an override of the instance they're in); a swapped nested instance keeps
  what its outer main overrode on matching layers as its own, so later edits of those in the main
  don't reach it. An instance whose size differs from its main keeps its size on the new main.
- Text ranges: `text.setRange {id, start, end, fill?, weight?, fontSize?, fontFamily?, fontStyle?, textDecoration?, ...}`
  styles characters `start` to `end` (offsets, end exclusive); `node.set` takes the same entries as
  `ranges: [{start, end, ...}]`, applied after `characters` in the same call.
- `instance.swapAt {component, x, y}` swaps the instance at a page point: of the instances under
  it (innermost first), the first showing a variant of the same component set, else the innermost
  (never one inside the dropped component); only text layers keep their overrides. The Assets
  panel does this when a component is dropped onto an instance with Alt (Option) held,
  highlighting that instance while dragging.
- Instance swap properties offer **preferred values**: `component.addProperty {type:
  "instanceSwap", default, preferred? [component or set ids]}` and `component.editProperty {name,
  preferred}`; `component.properties` lists them, and the Design panel's swap menus show them first.

### Slots

A slot is a frame inside a main component whose instances take any content of their own (add,
remove and reorder layers there, unlike the rest of an instance). It is a component property of type
`slot` (`component.properties` lists it: on a main with its `layers`, on an instance with
`value: {layer, edited, layers}`).

- **Define** (on the main): `component.makeSlot {id (a frame inside a main component), name?,
  preferred? [component or set ids]}` (the property is named after the frame by default; a new
  property goes last, as `component.properties` lists them in the order they were made, a rename
  keeping the place);
  `component.editProperty {name, preferred}`; `component.removeSlot {id}` (instances lose their own
  content in it). `component.addProperty {type: "slot", layer}` and `component.bindProperty {field:
  "slot"}` work too (one frame per component for a slot).
- **Fill** (on an instance): `instance.slotInsert {id (the slot layer, or the instance with `slot`
  (property name)), component, index?, replace?}` places an instance of a component in it; any
  structure command (`shape.*`, `node.reparent`, `edit.paste` with the slot selected, `edit.delete`,
  `node.reorder`, `instance.place` or a drag onto it) works inside it. The main's default content
  shows (and follows the main) until the slot is first edited; then the slot's layers are the
  instance's own (override group `slot`): kept across main updates, variant switches, copy/paste and
  detach, and instances placed there stand alone (their own overrides, properties and detach).
- **Reset**: `instance.resetSlot {id}` (or `component.resetOverride {id, group: "slot"}`, or
  `component.resetInstance`) brings back the main's default content.

`get_node` shows `"slot": "<property>"` on slot layers.

### Boolean groups

`bool.union` / `bool.subtract` / `bool.intersect` / `bool.exclude {ids?}` wrap layers in a new
boolean group, except: with one boolean group selected they set its operation (every operand follows
it again), and with layers inside boolean groups they set those operands' own operation. Each
operand above the bottom one combines with the result of the operands below it by its own
operation, or the group's (`node.set {operandOperation: union|subtract|intersect|exclude | null}`
on any operand, or `booleanOperation` on an operand that isn't itself a boolean group; on a group
`booleanOperation` is the group's). `get_node` shows `operandOperation` on operands that have one.
Operands stay editable layers: `select.children` (Enter) or a double-click selects them, `cmd: true`
clicks reach them directly, and moving, resizing or editing an operand's points (`vector.edit.*`)
updates the group's result on every pointer move, one undo step per gesture; a dragged operand
stays in its group. Clicks and `select.layersAt` hit a boolean group where its result is (a click in
a subtracted hole reaches what's behind it); while the group or one of its operands is selected, its
operands are hit instead, so each can be picked. `bool.flatten` bakes the result. Only the operands from the edited one up are
recombined during a drag (`figcraft_render::boolean`; timed by `cargo xtask bench`).

### Shape builder

The selected shapes' outlines split the canvas into regions (areas covered by the same shapes).
`shapeBuilder.regions {ids?}` lists them: an SVG `path` in page coordinates, the `sources` covering
each one (top-most first), the `parts` covering it (`{id, stroke}`: a shape's fill, or its stroke's
outlined area; top-most first), `bounds` and a `point` inside. Visible strokes take part as their
outlined areas, so stroked lines and open paths split the regions they cross and a stroke's band is a
region of its own. `shapeBuilder.merge {ids?, regions?, points?}` makes one vector from the regions
(by index, or the regions under page points), styled like the top-most fill or stroke over the first
one (a stroke's region is filled with the stroke's paints); `shapeBuilder.remove {ids?, regions?,
points?}` deletes them. Either way every shape covering a picked region loses that area (it becomes
a vector, or goes when nothing is left); the strokes of the shapes involved become outlined vectors
just above them (`outlines` in the result; an open path is replaced by its outline), and each call
is one undo step. The tool is `tool.shapeBuilder` (Shift+M):
click or drag across regions with `pointer` to merge, add `alt` to remove; `shapeBuilder.mode
{mode: merge|remove}` swaps what a plain click does.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"shapeBuilder.regions","params":{"ids":[2,3]}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"shapeBuilder.merge","params":{"ids":[2,3],"points":[[120,80],[160,80]]}}}}
```

### Text on a path and pattern fills

- **Text on a path**: `text.onPath {text?, path?, start?, flip?}` (default: the selected text layer
  and the other selected layer) puts a text layer on a vector's or shape's path: the text takes the
  path layer's place, transform and box, and the path layer is removed (`edit.undo` brings it back).
  The text also takes the path layer's effects when it has any, and its fills when one of them
  shows, each with its style and variable bindings; otherwise the text keeps its own.
  The baseline follows the path from `start` (0..1 of its length); the text's horizontal alignment
  places it there (left starts, centre centres, right ends at it); `flip` runs it on the other side
  the other way. Glyphs past an open path's end are hidden; a closed path (ellipse, rectangle) wraps
  them around; only the first subpath is followed. `text.pathOptions {start?, flip?, ids?}` changes
  them, `text.removeFromPath {ids?}` makes it plain auto-width text again. Resizing the layer
  scales the path. The text stays editable (`text.edit.*`, `type_text`); `get_node` shows
  `textPath {d (SVG path data in the layer's space), start, flip}`. Exports draw it as outlines
  (PDF too: not selectable); underline and strikethrough aren't drawn on a path. With the tool
  `tool.textOnPath`, a `pointer` press within 6 screen pixels of a shape's or vector's first
  subpath puts a new, empty text layer on it, starting at the press, and starts typing: the text
  also takes the path layer's constraints and effects, and its fills when one of them shows. Ending
  the edit with nothing typed puts the path layer back with no undo step. Locked layers and layers
  inside instances are skipped.
- **Pattern fills**: `fill.pattern {source (layer id), ids?, index?, tile? (grid|horizontalHex|
  verticalHex), scale?, spacing? [x, y], align? (start|center|end), opacity?}` makes the fill at
  `index` (default the top one) the source layer repeated, at `scale` × its own size with `spacing`
  between tiles; hex tiles shift every other row (column) by half a tile; `align` puts a tile in the
  box's top-left corner, centre or bottom-right corner. The fill is `{type: "pattern", source,
  tile, scale, spacing, align}` and can also be set with `fill.set {paint}`. It updates as the
  source changes; a layer can't tile itself or a layer containing it (a pattern nested more than
  two deep draws nothing). Copies made together with their source tile the copied source. Exports:
  SVG `<pattern>` and PDF tiling patterns of the source's vectors (a source with effects as an image
  of the tile); the canvas draws one tile at the zoom it shows (at most 2048 px a side) and repeats it.

### Importing SVG

`open_file {path}` opens an SVG as a new document; `run_command {command: "file.import", params:
{path | data + name, x?, y?, center?}}` adds it to the current page as a frame (top-left at `x, y`,
or centred there with `center: true`, as pasting does). It comes in editable: groups named from
their `id`, transforms baked into the layers, `<rect>`/`<circle>`/`<ellipse>`/`<line>` (and paths
tracing those outlines) as rectangles with their corner radius, ellipses and lines, everything else
as vectors; strokes with their width, dashes, caps, joins and miter limit; linear and radial
gradients with their exact handles (`gradientTransform`, `reflect`/`repeat` unrolled, a focal
point as the centre); patterns as image fills (fill, fit, crop or tile); clip paths as vector masks
and masks as luminance or alpha masks; shadow and blur filters (`feDropShadow`, the offset / blur /
flood / composite chains, colour-matrix shadows, inner shadows, `feMorphology` spread) as drop
shadows, inner shadows and layer blurs; opacity and `mix-blend-mode`; text as text layers (fonts
the SVG names when installed, anchors, letter spacing, styled `<tspan>` runs, stacked lines as one
layer; text on one `<textPath>` as text on a path, with its start offset and anchor); images as
image fills, and SVG images imported in place. CSS, `<use>`/`<symbol>`, units
and `viewBox`/`preserveAspectRatio` are resolved. The result's `warnings` list what was left out
(filters that aren't shadows or blurs, rotated repeating patterns, a clip path's own clip path).
Linked files are never read, only data URIs; documents nested more than 256 elements deep
(references followed) are refused.

### Importing `.fig` files

`open_file {path}` (a new, untitled document; the file is never saved over) and `file.import`
(pages appended) read `.fig` files, best effort. Each file carries the schema its data is encoded
with, so the data is decoded generically and mapped by field name onto the REST import below: the
same layers, paints, text, auto layout, components, styles, variables and prototyping come across,
with image fills from the file's own `images/` folder. Instances are rebuilt from their main
component with the overrides and property values the file records. Vectors come in as editable
vector networks (their outlines when the network is missing or damaged); sticky notes, shapes with
text, connectors, tables and similar layers come in as the closest frames, text layers and
vectors; set-variable, set-variable-mode and conditional actions come across; video fills are
skipped. The result's `opened.warnings` list what was approximated or skipped.

### Exporting `.fig` files (experimental)

`export {format: "fig", path?}` (or `run_command` `file.export {format: "fig"}`, or any `path`
ending in `.fig`) writes the whole document as a `.fig` file, from the same public format notes the
import uses: the layer tree, geometry, paints with image bytes, strokes, effects, text with styled
runs, vector networks, auto layout, constraints, components, sets, instances with their overrides
and property values, variable collections with their modes, variables and bindings, shared styles
with their layer links, and prototype interactions. `warnings` lists what was left out (comments,
Developer Mode data, some bindings and settings and the like). Round trips through FigCraft's own
importer are tested, and the example documents and small test files were opened in other software
(`docs/file-format-parity.md` says what was checked); other apps may not open every file. Without
`path` the file comes back as base64 `data`. Check one by opening it again:

```text
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"export","arguments":{"format":"fig","path":"/tmp/handoff.fig"}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open_file","arguments":{"path":"/tmp/handoff.fig"}}}
```

### Importing REST API file JSON

The JSON returned by the public REST API's file endpoint (`GET /v1/files/:key`, best with
`geometry=paths` so vectors carry their outlines) and its nodes endpoint opens like any document:
`open_file {path}` (a new, untitled document; the JSON is never saved over) or
`run_command {command: "file.import", params: {path}}` (pages appended to the current document,
with their flows, prototype settings and variables).
The result's `warnings` list what was skipped or approximated (unsupported layer, paint and effect
types, video triggers, controller triggers on more than one button, expression functions other than a variable mode lookup over a
variable and one of its modes, bindings to library
variables, instances of components outside the file, which come in as frames). Pages, the layer
tree, geometry, paints, strokes, effects, corners, constraints, auto layout, layout grids, exports,
text with styled runs, vectors, components, component sets, instances and component properties are
mapped, and so is prototyping: `interactions` (on click, hover, press, drag, after delay, mouse
enter/leave/down/up and key triggers, controller triggers as controller buttons; navigate, overlays, back, scroll to, change to, open link,
set variable (values, variable references and expressions), set variable mode and conditional
(if / else if / else over expressions) actions; dissolve, smart animate, move, push and slide transitions with their easing,
custom bezier and spring curves included), flow starting points, scroll overflow and fixed/sticky
layers, and the prototype device. Image fills keep their `imageRef` and show a grey
placeholder unless the image files sit in an `images` folder next to the JSON, named by `imageRef`
(`images/<imageRef>.png`); nothing is fetched from the network.

Variables come from the local variables response (`GET /v1/files/:key/variables/local`):
collections with their modes (the default mode first), values per mode, aliases and scopes. Pass it
as `variables` (a path, or the JSON object or text) to `open_file`, `file.open` or `file.import`,
put it next to the file as `<name>.variables.json` or `variables.json`, or embed its `meta` in the
file JSON. Layers' `boundVariables` (sizes, gaps and padding, corner radii, opacity, stroke weight and
per-side stroke weights, visibility, text, font properties, single solid fills and strokes) and `explicitVariableModes` then
link to them, so switching a mode with `variable.setMode` restyles the layers (`mode: null` sets a
frame back to Auto, inheriting its parent's mode).

The same JSON carries variables between FigCraft files: `variable.export {collections?, format?,
path?}` writes this file's collections (default: all but library copies) as a local variables
response (`format: "json"`, the default; colour calculations as the colour they show in each mode,
other collections in their default modes) or as CSS custom properties (`format: "css"`: the default
mode on `:root`, each other mode on `[data-<collection>="<mode>"]`, aliases as `var(--name)`, colour
calculations as the colour they show in that mode (other collections in their default modes), numbers
in px unless the layers bound to them, their scopes or the variables aliasing them make them an
opacity or a font weight, so `border-radius: var(--radius)` reads `12px`) or as
Dart constants for Flutter (`format: "dart"`: an `abstract final class` per collection and mode, the
default mode's named after the collection and the others after the collection and the mode, with a
`static const` `Color`, `double`, `String` or `bool` per variable; names become camelCase Dart
identifiers kept apart, aliases are resolved to their value in that mode) or as Uno Platform theme
resources (`format: "uno"`: one C# file, a `VariableResources` class deriving from `ResourceDictionary`
for `Resources.MergedDictionaries`; a collection of two or more modes fills the `Light` and `Dark`
theme dictionaries, each with the mode of its name, else the first mode the other theme doesn't take; other modes left out with a
warning, and a collection of one mode the dictionary itself, except a variable whose value differs
by theme (an alias into a themed collection), which goes in both themes; colours as `SolidColorBrush`, numbers
that measure corner radii as `CornerRadius` and other numbers as `double`, strings and `bool`s; keys
are the variable names in PascalCase, unique per file whatever `collections` exports; aliases and
colour calculations are resolved in each theme, every collection in its mode for that theme;
`warnings` names a variable that resolves to no value, left out, and a string cut at 10,000
characters) or as DTCG design tokens
(`format: "dtcg"`, format 2025.10: a group per collection, a token per variable nested by the `/`
parts of its name, colours as `colorSpace`/`components` objects, numbers as px dimensions or plain
numbers, aliases as `{group.token}`; strings, booleans, every mode's value and scopes under
`$extensions.ai.storyteller.figcraft`; `mode` names the mode written as `$value`, else the default;
`warnings` lists what was left out), and
returns `{text}` (or writes `path` and returns `{path}`). The JSON format also carries a top-level `textStyles` array beside `meta`, a FigCraft extension (the REST `styles` metadata has no values): each entry is what `style.list {type: "text"}` returns (`name`, `style`, `paragraph`, and `bound` holding the ids `meta.variables` is keyed by, which it holds only for the variables of the exported local collections, so a file's own export with `collections` left out of it names variables its `meta` lacks, and an import keeps such a binding on the style it replaces; an entry's `style` keys are snake_case and its `bound` keys camelCase, `bound.fontSize` binding `style.font_size`); CSS, Tailwind and Dart are variables only. `variable.import {variables}` (an object,
JSON text or a path to a regular file of at most 256 MiB;
`variableCollections` and `variables` under `meta` or at the top level) reads
one back: a collection joins this file's collection of the same name
(values matched by mode name, new modes and variables added, a same-named variable of another type
skipped with a warning; library copies and extended collections are never targets), others are
added; aliases are checked for loops; a `textStyles` array is read too (a style joins this file's text style of the same name, others are added; bindings follow the imported variables; one to a variable the JSON lacks (unless the style it replaces already holds that id), to a field the style lacks or to a variable of another type is dropped with a warning; at most 10,000 styles and 32 bindings each are read); it returns `{collections, variables, updated, styles: {added, updated}, warnings}`,
with a warning when the JSON holds no variables (`no variables found: expected meta.variables …`)
or fewer than its collections list in `variableIds`. A file holding a `$value` reads as DTCG design
tokens instead: each top-level group a collection (top-level tokens one named Tokens), each token a
variable named by its path, types handed down from groups; `color`, `dimension` (px, rem at 16 px),
`number`, `fontWeight`, `duration` (ms), `fontFamily`, strings, booleans and aliases come in, with the
modes the export listed, else into the default mode of this file's collection of that name; composite
tokens are skipped and counted in `warnings`. The
Variables editor's Import… and Export… buttons do the same through file dialogs.

Strokes take colour styles and variables like fills: `style.apply {style, target: "stroke"}` links
a colour style to the strokes (`styles.stroke`; edits of the style follow, `style.detach {which:
"stroke"}` keeps the colour), and `variable.bind` binds `strokeWeight` and each side's weight on its
own (`strokeTopWeight`, `strokeRightWeight`, `strokeBottomWeight`, `strokeLeftWeight`; binding or
setting one side with `node.set` turns on individual strokes, the other sides at the weight) to
number variables scoped for stroke weights.

`variable.bind` also binds gradient stops (`fills/<i>/stops/<j>/color`, `strokes/<i>/stops/<j>/color`;
the binding follows its stop when an earlier stop is removed and its paint when the list is
reordered) and variant properties of instances (`componentProperties/<property>` with a string
variable: the instance shows the variant its value names; a value naming no variant changes
nothing). The colour picker binds the selected stop; the Design panel's variant dropdowns take a
string variable.

### Comments

Comment threads live in the file, pinned to a page point or to a layer (`anchor`: a node id, or
`true` for the innermost frame under the point) so they move with it; when the layer is deleted the
pin stays where it was, on the nearest surviving parent. Driven with `run_command`:
`comment.add {x, y, text, page?, anchor?}` (returns `{id, link}`), `comment.reply {id, text}`,
`comment.edit {id, text, reply?}` and `comment.delete {id, reply?}` (a message is the thread's
first one, or `reply`: an index into its replies; deleting the first message deletes the thread),
`comment.react {id, emoji, reply?, on?}` (toggles your reaction), `comment.resolve {id, resolved?}`,
`comment.move {id, x, y, anchor?}` (pins it to the frame under the new point unless `anchor: false`).
An agent comments under its own name, never the user's: every command an MCP client runs acts as
that client's name from `initialize` (`clientInfo.title`, else `clientInfo.name`) with " (agent)"
after it, e.g. "Claude (agent)", or "AI agent" when the client gave none. Its messages, reactions
and read state are its own, it can edit and delete only its own messages, and its messages carry
`"agent": true` in `comment.list` (the app shows an **Agent** label by the name); the user's name in
Preferences is unchanged. It is set once per connection, so no command needs `author`; an `author`
param still wins. In the app, comments act as the name from Preferences (`pref.userName {name}`,
default "You"); only a message's author can edit or delete it. A first desktop start takes the
operating system account's name into that preference instead of "You"; the CLI, this server and a
`--control` run never ask the account (a `--control` run keeps a name already saved in Preferences),
so what an agent signs is the same on every machine. Threads signed or `@You`-mentioned from before a profile took a real
name stay in that person's Mine filter (and `@You` reports `you`); a file can't say which "You"
wrote a message, so editing, deleting, reacting and read marks still go by the name a message was
signed with. `@Name` in a
message mentions someone (`comment.people` lists the names used in the file: everyone who wrote or
reacted, and every name a message @mentions, once each in any case; and, as `you`, who is acting).

Read state is kept per name: a new message is unread for everyone but its author;
`comment.markRead {id? | link?, read?}` marks one thread (or, without `id`, all of them) read or
unread (not an undo step). `comment.list {page? | "all", filter? (all|open|resolved|mine|unread),
sort? (date|page), query?, frame?, mentions?}` returns the threads with their position, `frame`/`frameName`,
`pageName`, `unread`, `link` and replies (with `edited` times and `reactions`). Each message, the
first and every reply, has `mentions`: the names it @mentions by the rule the app highlights them
with, `{name, known, you}` each. `known` means the file's people (`comment.people`, or you) have
the name, spelt as they spell it; `you` means it names you (or `author`). `@Name` counts at the
start of the text or after a character that isn't a letter or digit, so `a@b.com` mentions nobody;
an unknown name is the letters and digits after the `@`. `mentions: "<name>"` (any case; a leading
`@` is fine) lists only the threads where a message, the first or a reply, mentions that name as
those `mentions` report it, combined with the other filters: `{"mentions": "Claude", "filter":
"unread"}` is the unread threads that tag Claude. `@Ada Lovelace` mentions "Ada Lovelace", not
"Ada", when the file knows Ada Lovelace; a name nobody in the file has can still be several words
(`"Zoe Smith"` finds `@Zoe Smith`). Links are
`figcraft://comment/<id>`: `comment.link {id}` returns one, `comment.open {id | link, view?}` goes
to its page, zooms to its frame (`fit`, the default; `center` keeps the zoom; `keep` doesn't move)
and opens it in the app, and `comment.next {id?, dir?, …list params}` (`mentions` too) steps to the
next or previous thread of a list the same way. Both return the thread as `comment.list` lists it,
with each message's `mentions`. `comment.zoom {ids}` zooms in on a group of pins. Comment ids made in
a live session are large numbers (their creator's id space): pass them back as given.

An agent can read every open thread as one resource (`figcraft://comments`) or call
`comment.list`; `comment.prompt {ids?, page? (default "all"), filter? (default open), sort?,
query?, includeResolved?}` returns `{count, truncated, text, comments}`, where `text` is a Markdown
task brief with the document, each thread's page, frame, anchor, point, messages, replies and link,
and the instructions to fix, reply and resolve. `comments` is bounded metadata for at most 200 of
the selected threads (id, page, frame, anchor, status, link, author, preview, reply count and
`mentions`: the names the whole thread @mentions, as `comment.list` reports them per message, at most
32 with names cut to 80 characters), not the full threads: use `comment.list` for those. The Comments panel's **Copy for AI** action uses
it. The `fix_comments` prompt runs the review loop: inspect the anchored layer, make the
smallest change (one `batch` per thread), reply with what changed, verify with a screenshot, then
resolve. Reply before resolving: `comment.reply` reopens a thread, so resolving first and replying
after leaves it open again. `auto_resolve: "no"` makes the agent reply and leave the thread for the
user. Comments are the feedback queue for any MCP client.

While attached, `wait_for_changes` long-polls the app's event log: `comment.added`, `comment.replied`,
`comment.edited`, `comment.reacted`, `comment.resolved`, `comment.moved` and `comment.deleted` carry
`{command, commentId, reply}`. Read the thread with `comment.list` after an event. A `batch` that
rolls back reports none of its steps' events. The log keeps the newest 1024 events; `reset: true`
means the cursor is ahead (the app restarted), and `dropped` counts events older than the retained
window. Headless returns immediately; the control method behind it is `events.poll` (see
[control-protocol.md](control-protocol.md)).

### Version history

Named snapshots of the document, kept in the `.figcraft` file (they persist once the file is saved;
a new, renamed or deleted version marks the file as changed). Driven with `run_command`:
`file.saveVersion {name?, description?}` (returns `{id, index, name, description, time}`; untitled
versions are named "Version N"; works on a file with no path and takes `document` like any command;
`run_command` is the way to call it, there is no separate tool), `version.list` (oldest first; `time` is Unix seconds),
`version.restore {id | index}` (replaces the design with the version as one undo step; the file
name and the comments stay, comments on layers the version lacks staying where they were, and the
design it replaces is first kept as an autosave unless a version of it was just saved or restored),
`version.rename {id | index, name, description?}` (a titled autosave becomes a named version),
`version.delete {id | index}` and
`version.duplicate {id | index}` (opens the version as a new document tab).
`version.preview {id | index}` shows a version in place of the document, read-only: edits, undo and
gestures are refused until `version.restore` keeps it or `version.exitPreview` goes back. Saving,
closing or saving a version ends the preview first, and `version.list` marks the shown version
`previewing`. Indexes are validated
(a negative or out-of-range index is an error). A file keeps at most 100 versions.
`version.autosave` saves an automatic checkpoint (`auto: true`, named "Autosave") when the document
has unsaved changes since its last version; the app runs it every 30 minutes for each open document,
and a file keeps the newest 20 autosaves (user versions are never dropped for them). Merging a
branch adds the main file as it was (an autosave, when it changed since its last version) and then
`Merged “<branch>”`. `file.versionHistory` returns the same list and opens the panel in the app.
Versions stay with the person who saved them: in a live session they aren't shared.

### Branches

A branch is a copy of the file to try changes in, reviewed against the main file and merged back.
Branches are kept in the main `.figcraft` file (saving either tab saves the main file with its
branches). Driven with `run_command`:

- `branch.create {name?}` copies the file into a new branch tab and returns `{id, name, index}`.
  The branch remembers the file as it is now (its base) and makes new ids in its own id space, so
  layers, styles and comments made on both sides never clash. Its history starts with a `Branch
  created` version.
- `branch.list` lists the branches of the file shown (or of the file a branch tab belongs to):
  `[{id, name, time, state: active|merged|archived, index?}]` (`index`: its open tab).
- `branch.open {id}` opens a branch in a tab (or switches to it). Edit it like any document.
- `branch.review {id?}` (default: the branch tab shown) returns what changed on each side since the
  base and the conflicts: `{branch: {layers, document, truncated}, main: {…}, conflicts: [{key, id?,
  name, property, branch, main, deletedBy?}]}`. `layers` are the changed layers with their property
  changes formatted like Inspect (`fill #2563EB → #DC2626`); `document` lists styles, variables,
  comments and file settings. A conflict is the same property changed on both sides to different
  values (key `<layer id>/<property>`, e.g. `4/fills`; fills, strokes, effects, layout grids,
  export settings, guides, prototype interactions, annotations and Developer Mode resources compare item
  by item, so changing different items of one list on each side, or adding items at its end on one
  side, merges without a conflict; other lists, such as code links, compare whole; a layer's parent
  and position are one property, `parent`; auto layout settings, `layout` and `childLayout`, compare
  field by field, each field changed both ways its own conflict, `<layer id>/layout.padding`; sizes and
  places auto layout works out, and values a layer in an instance takes from its main, are never
  conflicts: the merged file works them out again), a layer deleted on one side while the other edited it or what's inside it
  (`<layer id>/layer`, with `deletedBy`), or a document-level entry or setting changed on both sides
  (`style/<id>`, `variable/<id>`, `comment/<id>`, `doc/<property>`…).
- `branch.merge {id?, resolutions?}` merges the branch into the main file as one undo step,
  archives it (`state: merged`), closes its tab and shows the main file; the main file's version
  history gets a version for the merge (`Merged “<name>”`, after an autosave of main as it was when it had changed). `resolutions` maps every
  conflict key to `"branch"` or `"main"`; the merge is refused while a conflict has none, so
  neither side's work is dropped without a choice.
- `branch.updateFromMain {id?, resolutions?}` brings the main file's changes since the base into the
  branch the same way (the new base is the main file as it is now) and adds an `Updated from main`
  version to the branch's history. It is not undoable: the branch tab's undo history starts over.
- `branch.archive {id?}` sets a branch aside without merging (it stays in the file and can still be
  opened, but not merged).

Each branch keeps its own version history: on a branch tab, `file.saveVersion`, `version.autosave`
and the `version.*` commands (list, preview, restore, rename, delete, duplicate) act on the
branch's versions, which are saved in the file with the branch and stay with it when it is merged
or archived.

In a live session branches work the same way and stay with the person who made them (others
don't see them). A branch made in the session makes its ids in your own client space, far above
the ids the main file makes, so the session server takes them. Everyone's edits on main while the
branch is open are main's changes in the review (against the branch's own base), and conflicts
with them are resolved as offline. `branch.merge` is one edit of the session document: everyone
gets it, and it is one step of your own undo history. It is refused on a view link, and for a
branch made outside the session (or in an earlier one) whose new layers, styles, variables or
comments lie in another id space, which the server would refuse; merge those once the file has
left the session. While a session is still starting, branch commands that need your client id
wait for it.

### Collaboration changes

`collab.diff {against? (undo: the last undoable action, the default | saved: since the last
save)}` returns `{changes, count, bytes}`: the change batch a live session would send for that edit
(per-property `create` / `set` / `delete` and document-level changes, see
`docs/collab-protocol.md`) and its binary size. It changes nothing. In a live session, where undo
is per user (`edit.undo` / `edit.redo` take back only your own steps, see
`docs/collab-protocol.md`), only `saved` applies.

### Windows

The attached desktop app can show files in several windows, each with its own tabs; the files,
preferences, libraries and clipboard are shared. `run_command` with `window.new {path?, index?}`
opens one (a new file, the file at `path`, or open file `index` moved out of its window) and
`window.focus {id}` brings one to the front; `inspect_ui` lists them as `windows` (`id`, `main`,
`title`, `files`, `active`, `focused`). Tools act on the window in front (the last one opened, focused or clicked):
focus a window before working on its files, and pass its id to `screenshot {window}` to see it.
Headless (one session, no windows) and in the browser the two commands do nothing.

### Naming the document

Tools act on the file in front, so with an attached app a tab the user clicks mid-task would
change where the next edit lands. `run_command`, `batch`, `create_node`, `set_properties`,
`inspect_document`, `get_node`, `select`, `find_nodes`, `get_nodes`, `contact_sheet`, `export`,
`screenshot`, `save_file`, `undo` and `redo`
take an optional `document`: the file's `id` (in `run_command {command: "doc.list"}`, and the `id`
of the `document` outline `open_file` and `inspect_document` return) or the path of an open file.
The call acts on that file and ordinary reads and edits keep the tab in front. Explicit file/tab
commands (`file.open`, `file.new`, `doc.switch`, `doc.nextTab`, `doc.previousTab`) and player commands
(`proto.present`, `proto.preview`) keep the requested file in front, including successful commands
inside a batch. Failed groups discard their UI requests and explicit selection. `run_command {command: "file.open", params: {path, activate: false}}` opens a file (or finds it
among the open ones) without leaving the tab in front, and returns the file's `id` for `document`. A
file that isn't open is an error. `doc.list` gives an agent each open file's `id`, name and state, not
where it is on disk (#1117). `screenshot {window}` captures what the window shows, so it
needs the file in front. Over the control channel, `engine.execute`, `document.inspect`,
`node.get` and `ui.render` take the same `document`; other methods refuse one naming a file behind
the tab in front. Headless sessions take it too.

### Stale context, cancelling and progress

- **`rev` and `ifRev`.** `get_node`, `inspect_document`, `find_nodes` and `get_selection` results
  carry `rev`, the document's revision (control method `doc.revision`; every command, undo and redo
  on the document moves it, selection and view commands included, and reading does not). The write
  tools `set_properties`, `run_command`, `batch`, `create_node`, `propagate_change`, `run_script`,
  `fill_instances`, `swap_component`, `replace_color`, `undo` and `redo` take `ifRev` (an `undo` guarded by `ifRev` cannot revert another agent's step; see *Several agents* below): when the document is at another revision the call changes nothing and fails with
  `stale: you read revision N, the document is at M (k commands since)` plus the labels of the
  latest undo steps, so an agent working from old context re-reads. A guarded call that succeeds
  returns the new `rev` to chain the next one. `ifRev` guards one document: not with `documents`.
  An app from before `doc.revision` cannot check it and says so. The check is made twice: before
  the call, and again by the app in the same turn as the command (`expectRev` on `engine.execute`,
  compared before the command runs), so an edit that lands in between is refused with the same
  `stale` message instead of being overwritten. The `rev` of a guarded success is the one the app
  reports for that same call. An app from before `expectRev` ignores it and keeps the first check only.
- **Cancelling.** With the stdio server a client's `notifications/cancelled` drops the request it
  names if that has not started (no reply is sent). A request already running cannot be interrupted:
  the backend call blocks until the app answers. `diagnostics` reports `requests`: the request it
  runs in, how many are queued, how many were cancelled before starting and the last finished call.
- **Progress.** A `tools/call` with `_meta.progressToken` for `run_script`, `import_html` or
  `export_many` gets a `notifications/progress` (progress 0 of 1) when the call starts and one
  (1 of 1) when it finishes, before the result; there are no values in between.

### Target document, many documents, copying and versions

Humans work in the window with several tabs, and several agents may work in parallel, so an agent
should not depend on which tab is in front.

- **Target document.** `open_file` with an attached app opens the file in a background tab
  (`file.open {activate: false}`): the user's tab and view stay as they are, and the file becomes
  the session's *target document*. Every later call without `document` acts on it, except
  `list_commands`, `open_file`, `diagnostics`, `inspect_ui`, `wait_for_changes` and the canvas
  drivers `pointer`, `key` and `type_text`, which always use the file in front (and so does
  `screenshot {window}`). `open_file {focus: true}` also switches the window to the file. A
  `document` argument wins over the target. `use_document {document}` sets the target to another
  open file (id, path or name), `use_document {document: null}` clears it so calls act on the file
  in front again. If the target tab is closed, reloaded or reverted, the next failing call clears
  it and says so. After a target the agent chose was lost, reads go on in the file in
  front with a notice, and the next write is refused once, naming the lost document by its title and asking for
  `use_document`, `open_file` or a `document` param; repeating it then writes to the file in front.
  A session that never chose a target is not affected. When the app restarts (it makes a new
  control token) its document numbers start over: the target is cleared, a call that named an old
  number is not sent, and the next result says so. Paths given to `export_many {dir}`, `export
  {path}`, `save_file` and `open_file` are made absolute by the server, since the app resolves
  relative ones against its own folder; URLs and `figcraft:` links are left as they are. Headless sessions have no tabs
  to protect: `open_file` activates the file there. `diagnostics` reports `target`.
- **Several documents in one call.** `find_nodes`, `set_properties`, `run_command` and `get_nodes`
  take `documents`: `"all"` or a list of document ids (at most 100, not together with
  `document`). The call runs once per file and returns
  `{documents: [{document, name, ok, result | error}], totalMatched?}`; `find_nodes` adds a flat
  `total`. A file where the call fails does not stop the others (the call is an error only when it
  fails in every file); for `set_properties` a file where `where` matches nothing reports
  `matched: 0`. With `where` this changes "every screen that has this element" in one call; use
  `dryRun` first.
- **Copying between files.** `copy_between_documents {from, to, ids | where | page, parent?, x?, y?}`
  runs `edit.copy` in `from` and `edit.paste` (with `keepSelection`) in `to`, so neither tab
  changes and neither selection moves. `parent` is a layer of `to`; `x` and `y` (together) are the
  page coordinates of the pasted top-left. It returns `{copied, newIds, from, to}`. The copy
  buffer is the app's single clipboard: two agents copying at the same moment can paste each
  other's layers.
- **Versions** (the history `version.*` keeps in the file; see Version history). `checkpoint
  {name?, description?}` saves a version of the document as it is (`file.saveVersion`; the file on
  disk is not written), `list_versions {limit?}` lists them, `restore_version {id, confirm: true}`
  replaces the design with one (refused without `confirm`; the engine first keeps the replaced
  state as an Autosave version, unless a version of it was just saved or restored, and the restore
  is one undo step), and `compare_version {id, node?}` shows what changed since a version with
  `dev.compare` (one top-level frame or section, or all of the current page's). After a bulk edit,
  `check_changes {since}` returns only the new layout, accessibility, token and overflow issues
  against a checkpoint and `visual_diff {since}` the frames whose pixels changed. All take
  `document`. `changesets {action}` names a task's edits (`begin {label}` … `end`) and later
  reverts just that change with `revert {id}` while keeping the changes made after it, unless
  they touched the same layers (then it names them and points to `restore_version`).
- **Several agents.** Every MCP connection is labelled by the server: the client's name and a short
  suffix of its own (`Claude #3a1f`), so two agents of one client are two callers. The label goes
  to the engine as `engine.execute {session}` (next to `agent`, see the control protocol).
  - *Undo and redo.* The history is one stack per file. An agent's `undo` or `redo` is refused,
    naming the other connection, when the newest step (or, for redo, the step to redo) was made by
    another agent connection; the user's own undo in the window always works, and so does the
    agent's once the other step is undone. `changesets` reverts one agent's layers instead.
  - *Who owns a file.* A file an agent opens (`open_file`, `file.new`, an import) records that
    connection as its owner (`owner` in `diagnostics`). An agent's `file.close` is refused, with an
    error that names the owner, for a file another connection opened; a file the user opened is
    closed by an agent only while it has no unsaved changes. The user closes any file. Opening a
    file again from the window takes it over. Another agent opening the same path gets the same tab.
  - *When a connection ends* (the client closes the stream), the files it opened that have no
    unsaved changes and that the user did not edit or open themselves are closed
    (`file.close {ifIdle: true}`); the rest stay open and no longer have an owner, so a later
    connection closes one once it is saved. A killed server leaves its files open and owned.
  - *A closed file.* A call that names a file another client closed fails with
    `no open document N: it was closed by another client (<label>)` (or `by the user`).
- **Document ids.** `document` takes the numeric `id` from `doc.list` (a number or its text,
  `"3"`), else an open file's path, else a name when only one open file has it; several files with
  one name give an error that lists their ids. A file whose name is all digits is reached by its
  path or id.
- **Auto-save guard.** An agent's edits live in the app's memory until the file is saved. When
  `figcraft-cli mcp` attaches to the app (and each time it attaches again) it asks
  `pref.autoSave`; if auto-save is off it turns it on, and the next tool result carries the line
  "auto-save was off: the MCP server turned it on, so the agent's changes reach the file".
  `FIGCRAFT_MCP_NO_AUTOSAVE=1` in the server's environment leaves the preference alone.
  `diagnostics` reports `autoSave`. Headless sessions are unchanged. Auto-save writes only files
  that have a path: an untitled file (made by `file.new`, say) is never written until `save_file`
  gives it one, and `diagnostics` says so per file (`untitled`, `autoSaveNote`). Each edit restarts
  the 3 s wait, but a file is written at the latest 30 s after its first unsaved change even when
  edits keep arriving.

### Live sessions

People (and agents) edit one file together and see each other's cursors, selections and
viewports. Both the headless session and the attached app can host and join (the web build can
join but not host); each call takes in what happened since the last one and sends your edits (a
joined file opens as a new document).

Sessions are per document: every open document has its own session or none, and several run at
once (host one document, join another, publish a third). They keep syncing while another document
is active; there your presence is empty (no cursor, selection or view). An attached agent's own
presence in the app (above) is never part of a live session's presence. The `collab.*` commands
and `collab.peers` are about the **active document's** session (`doc.switch {index}` changes which
one that is), and `sessions` in `collab.peers` lists them all. Closing a document ends its session
only: a host stops hosting it, a guest leaves it.

- `collab.share {via?, access?, server?, name?, port?, bind?}` shares the active document with a
  **join code**, the short way to do what `collab.publish` and `collab.host` do. `via: "online"`
  (the default) publishes it to the server in Preferences (`pref.publishServer {url?}`: the
  FigCraft server unless changed; `{url: ""}` turns online sharing off, `{}` goes back to the
  built-in one; `server` names another for this call, with `?key=…` when it needs its key) and
  returns `status: "connecting"`; once `collab.peers` says `"live"`, `code` is the code to give
  others (`K7M-2QX-9TD`) and `share` is `{via, access, shared, editCode, viewCode, commentCode, editLink,
  viewLink, commentLink}`: links and codes made for others (`published.edit` / `published.view` and `link` are
  your own way in; keep them). `access: "view"` (or calling again with it while shared) makes
  `code` the view-only one, and `access: "comment"` the one for viewing and commenting (whoever
  joins with it adds, replies to, reacts to and resolves comments but can't change the design;
  `commentCode` is null from a server older than comment links, and asking for it then fails). A server older than join codes leaves `code` null: give
  `share.editLink` / `share.viewLink` instead. `via: "local"`
  hosts the document for people on the same network and returns at once with a longer `code`
  (20 symbols, carrying this machine's IPv4 address, the port and the session's secret; `bind:
  "local"` keeps it to this machine); everyone who joins edits. **Calling it publishes the
  document to a server other people run: do it only when asked to share.** `collab.stop {}` stops
  the sharing. Local: the session ends for everyone (`{ended: true}`). Online: `{ended: false,
  shared: false}`: the others' links and codes are revoked and they are disconnected at once (with
  their copy), while you stay in the file, which stays on the server, open only to you
  (`share.shared` is false, `code` null); `collab.share {}` then shares the same file again with
  new codes, `collab.leave {}` leaves it there, and `collab.manageFile {file, action: "remove"}`
  takes it off the server (the file is recorded with your online files: see `collab.files`
  below).
- `collab.host {port?, bind?}` starts hosting the active document (a session that document was in
  ends; other documents' sessions go on): `bind` is `"local"` (this
  machine, the default), `"lan"` (the local network) or an interface address; the port is 47900,
  or any free one when it's taken, as it is for a second hosted document (`port` picks one, 0
  any). Returns the session as
  `collab.peers` does, with `link` (`figcraft://join?host=…&file=…&token=…`) and `url`
  (`ws://…/?file=…&token=…`); bound to any address but this machine's, the session serves TLS
  with its own certificate and they pin it (`figcraft://join?server=wss://…&cert=…&file=…&token=…`,
  `wss://…/?cert=…&file=…&token=…`; see `docs/collab-protocol.md`): both carry the session's secret, so share them only with people you
  invite. `collab.stop {}` ends the active document's session.
- `collab.join {code}` or `collab.join {link}` (a join code of either kind: spaces, dashes and
  case don't matter, `O` reads as `0` and `I` or `L` as `1`; or a link in any form: an app's
  invite, a `figcraft-server` share link, or the `ws(s)://…?file=…&token=…` URL; either parameter
  takes either) returns at once with the new session (`session`, `status:
  "connecting"`) and touches no other document's session. Its file opens as a new document, which
  becomes the active one: poll
  `collab.peers` until `status` is `"live"`. Until then the join shows on the document it was
  started from when that one isn't in a session itself, and in `sessions` either way, where it
  becomes `"failed"` with a `reason` when it can't be joined ("No session with that code", "That
  code has expired or its sharing was stopped", "Couldn't reach the server (…)", too many wrong
  codes from your address, a wrong token, a full
  session, a revoked link, an unreachable host, a `wss://` server whose certificate isn't trusted:
  see `FIGCRAFT_CA_FILE` in [`server.md`](server.md#behind-a-reverse-proxy-tls)). `collab.leave {}`
  leaves the active document's session (or ends a join started from it that is still on its way
  or failed), and `collab.leave {session}` the session with that id (from `sessions`), whichever
  document is active; the synced document stays open as your copy. `collab.reconnect {}` acts on
  the active document's lost session: a reconnect that is waiting tries now, and a session you
  joined that couldn't go on is joined again in its tab. A dropped connection keeps reconnecting
  until you leave (see *Reconnect* in [`collab-protocol.md`](collab-protocol.md)).
- `collab.publish {server, name?, key?}` puts the active document on a `figcraft-server`
  ([`server.md`](server.md)) and syncs it from there (as that document's session; others go on): `server` is the address
  `figcraft-server key` prints (`ws://host:47900/?key=…`; or give `key` separately), `name` the
  file's name (default: the document's). It returns at once with `status: "connecting"`; the
  document is read-only until the upload is done, then `collab.peers` has `published: {server,
  file, name, edit, view}` with the file's first edit link and view link (they carry their
  tokens: share them like passwords). Someone joining with the view link gets `access: "view"`:
  every edit on the synced document is refused with "View only: …" (the server refuses them too).
  With a comment link (`access: "comment"`) the comment commands work and sync, and every other edit
  is refused with "Can comment: …".
  On a server open to the public ([`server.md`](server.md#running-a-public-server)) `server` needs no
  key (`wss://figcraft.example.com/`): `published` then also has `owner` (the owner token, shown this
  once: keep it) and `expires` (when the server deletes the file unless someone opens it, seconds
  since 1970), and `hosting` says who runs the server. So does a server that keeps a workspace for
  its team ([`server.md`](server.md#a-workspace-for-the-team), `team_publish`), with `expires` null:
  the file is on its team list (`collab.files {refresh: true}`, `team`) for everyone at once. A
  server that isn't open answers that it takes files only with its key (`reason` in `collab.peers`).
- `collab.serverInfo {server}` → `{open, operator, terms, idleDays, maxFileMb, expires}`: what a
  server says about its hosting, before publishing (`open`: no key needed; `idleDays`: how long
  files published without the key are kept unopened, null when they are kept). A server older
  than open hosting is reported as taking files only with its key.
- `collab.files {refresh?}` → `{files: [{server, host, file, name, created, opened, shared, code,
  viewCode, state, expires, session, document, hasOwnerToken}], problems: [{server, host, state,
  reason}], max}`: **your online files**, the files this session (or, attached, the app with its
  saved preferences) put on a server without the server's key, most recently opened first. `file`
  is the id the other commands take; `shared` says whether others get in now, with `code` /
  `viewCode` to hand out; `session` and `document` name the session and open document a file is
  in, or are null. Without `refresh` nothing is asked of any server and `state` is what was last
  heard (`"unknown"` until asked). `refresh: true` asks each server once what became of its files:
  `"online"`, or `"gone"` (removed, or expired unopened); a name changed elsewhere and links
  revoked elsewhere are taken over. A server that can't be reached, or is older than the request,
  is listed in `problems` (`state: "offline"` with the `reason`, or `"unsupported"`) and its
  files stay as they were. **Owner tokens and your own links are never in the result**
  (`hasOwnerToken: true` stands for the token); they are kept with the preferences. The headless
  session keeps its list only while it runs: note `published.owner` from `collab.peers` if a file
  must be managed after it ends.
- `collab.openFile {file, server?}` joins one of your online files again as its owner →
  `{session, status: "connecting", document, alreadyOpen, file, server, name}`; it opens as a new
  document (poll `collab.peers` until `"live"`), where `collab.stop {}` and `collab.share {}` stop
  and start its sharing. A file that is open already becomes the active document instead
  (`alreadyOpen: true`, `document` its index). `server` is needed only when files on several
  servers share an id. A file whose `state` is `"gone"` is refused.
- `collab.forgetFile {file, server?}` → `{forgotten, file, server, onServer}` drops a file from
  the list **on this computer only**: the file stays on its server (`onServer`) until it expires,
  and can't be managed from here again. To take it off the server use `collab.manageFile {file,
  action: "remove"}` instead.
- `collab.recoverFile {path, file, server?, session, client, seq}` is what the desktop app's crash
  recovery runs for the copy of an online file (the last three come from the note beside the
  copy): it joins the file as its owner and keeps the copy until the file arrives, then discards
  it (the server has everything), applies its unconfirmed changes on top as one synced edit, or
  opens it beside the file as "<name> (recovered copy)"; a file that can't be joined opens the
  copy as an unsaved document. Returns `{session, status: "connecting"}`.
- `collab.manageFile {file, action, server?, owner?, …}` manages a file published without the key,
  with its owner token. `server` and `owner` default to what is recorded for one of your online
  files (`collab.files`); give both for a file that isn't recorded here. `links` → `{links: [{id,
  access, label, created}]}`; `createLink {access?: view|edit, label?}` → `{id, access, link}` (a
  new share link, shown once); `revoke {link}` (whoever joined with it is disconnected); `share`
  → `{shared: true, code, viewCode, editLink, viewLink}` (new links and join codes for others; the
  same ones when it is shared already) and `unshare` → `{shared: false, …}` (the recorded links
  and codes are revoked and whoever joined with them is disconnected; the file stays yours on the
  server); `rename {name}` (its name on the server and in your list) and `remove` (the file is
  deleted from the server, whoever is in it is disconnected, it leaves your list and a session
  open on it here ends, its document staying open as a copy) → `{done}`. A wrong token, or
  another file's, is refused. With the server's key instead of an owner token (`key`, or
  `?key=…` in `server`) it manages any file on that server as its operator, those published with
  the key included.
- `collab.serverFiles {server, key?}` lists every file a server keeps, asked with its key (`key`, or
  `?key=…` in `server`) → `{files: [{file, name, created, updated, people, bytes}]}`; each `file`
  goes to `collab.manageFile` with the same server and key. Home ▸ Online ▸ Files on a server… is
  the same in the app.
- `collab.report {reason}` (at most 500 characters) reports the file you joined on a server to its
  operator → `{sent}`; the session's message says when the server kept it, or why not (ten an hour
  per address). Servers older than this version don't take reports (`hosting` is null).
- `collab.peers {}` → the active document's session: `{available, canHost (false in the web
  build), session (its id; null when the document isn't in a session: then `status` is `"off"`
  and the rest is null or empty), status
  (off|connecting|live|reconnecting|failed), reason?,
  attempt?, role (host|guest), me, name, color, fileName, pages, link, url, address, network,
  access (edit|view|comment), readOnly (the active document can't be edited now: view only,
  comment only, or being published), published (a file you published: {server, file, name, edit, view, owner, expires}),
  code (the join code to give others when the document was shared with `collab.share`, else
  null), share ({via: online|local, access, shared, editCode, viewCode, commentCode, editLink, viewLink,
  commentLink}, or
  null; `shared: false`: your file on a server, not shared now),
  hosting (what the server of the file you're in says: {open, operator, terms, idleDays, maxFileMb,
  expires}, or null),
  follow, signals (the host passes cursor chat and spotlights on), chat (your cursor chat),
  spotlight (who spotlights, or null), spotlighting (you do), syncing (the document arrived),
  document (the index of the synced open document),
  editing (the text layer you are typing in: {node, layer, caret, selection}, or null), peers: [{id,
  name, color, editing (the text layer they are typing in, same shape, or null), chat (their open
  cursor chat message, or null), presence: {cursor:
  [page, x, y], selection: [ids], viewport: [page, x, y, w, h], editing_text: {node, caret,
  selection?}}}], sessions: [{session, document (the index of its open document; null for a join
  on its way), status, reason, role, fileName, link, peers (how many others are in it)}]}`.
  `sessions` is every session of the app, whichever document is active. Carets and selections
  count characters; someone's typing syncs when they
  finish, so their caret may be past the end of your copy until then. Starting `text.edit.begin`
  in a layer someone else is typing in sets the message "<name> is editing this text too: the
  version finished last is kept" (both edits sync as whole values when each person finishes; the
  last one wins).
- `collab.cursor {x, y}` puts your cursor at a page position (omit both to hide it): an agent's
  pointer. Your selection, page and view go out by themselves when they change.
- `collab.follow {client}` follows that person's viewport; `collab.follow {}` stops (so does any
  pan or zoom of your own, or Escape).
- `collab.removePerson {client}` removes that person from the session: they are told the session
  is over for them (they keep their copy and don't reconnect), and their address can't join the
  file again while the session runs. Only the person hosting, or the owner of a
  file on a server (with its owner token), can; a server older than this request says it can't.
  Returns `{removed, name}`.
- `collab.cursorChat {text}` shows `text` next to your cursor for everyone in the session (put the
  cursor somewhere first with `collab.cursor`): at most 100 characters, control characters become
  spaces, `""` closes it. Others see it fade 5 seconds after its last change, so send it again to
  keep it up. Without `text` it opens the chat box in the app (`/` on the canvas), which a
  programmatic call never does: it returns `{open}`. Others' messages are each peer's `chat` in
  `collab.peers`.
- `collab.spotlight {on?}` (no `on`: switch) asks everyone in the session to follow your view and
  page; people who join later follow too, and anyone who pans or zooms stops following (the
  spotlight goes on; they can follow again). Someone else's spotlight takes over yours. Returns
  `{spotlighting}`. Both commands need a live session whose host is this version or newer (`signals`
  in `collab.peers`); otherwise they say why.
- Styles, variables, collections, modes and comments you create on the session's document take
  ids from your own id space (`S:<n>`, `VariableID:<n>`, … with large numbers), so two people
  creating them at once never overwrite each other's; outside a session ids look as before (`S:1`,
  `VariableID:1`…).
- On the session's document every command (or `batch`, or gesture) is one step of your own undo
  history: `edit.undo` / `edit.redo` take back only your steps and leave what others changed since.
  An edit the host refuses (someone deleted the layer) is rolled back and the reason is the
  session's message. While the connection is reconnecting, editing goes on; the edits go out when
  it is back (the same client, catching up with what it missed).
- `collab.registerLinks {on?}` → `{on, registered}` makes the desktop app the opener of
  `figcraft://` invite links, or stops (no `on`: switch). Only where the app registers them itself
  (Windows, per user); elsewhere it reports the command unavailable. It also sets the
  Preferences checkbox. Starting the app with an invite link (`figcraft "figcraft://join?…"`)
  joins that session.
- **Opening a file while FigCraft runs.** `figcraft file.figcraft`, a double-click in the file
  manager, Open with, the Launcher, the Start menu and a `figcraft://join` link do not start a
  second window: one window owns the settings folder (`instance.lock`, with its port and token in
  `instance.json` there; `docs/control-protocol.md`, *The hand-off channel*). A later launch hands it
  its files in order, queued as tabs behind one progress card (or shows the Join dialog with the
  link), brings it to the front and exits before it shows a window; a launch with no file only
  brings it to the front. If the window cannot be reached within about 10 s, that launch opens a
  window of its own, without restoring the last session. `--control`, `FIGCRAFT_CONTROL_PORT` and
  the `--automation-*` flags keep a process of their own, and the hand-off does not use the
  `--control` port. An agent never switches the user's tab or takes the window's focus: `file.open` called by an agent (any MCP call, or
  `engine.execute` with `agent`) opens the file behind the tab in front unless the call passes
  `activate: true`.

### Plugins

Sandboxed WebAssembly plugins act through the same commands (see [`plugins.md`](plugins.md) for the
manifest, the ABI and the Rust SDK). Driven with `run_command`: `plugin.import {path}` (a
`figcraft-plugin.json` or its folder) or `plugin.import {manifest, wasm}` (the manifest as an
object or JSON text and the module as base64, for this session only), `plugin.list`,
`plugin.remove {id}`, and `plugin.run {id, command?, params?, fuel?}`, which returns
`{plugin, command, output, logs, calls, fuel, panel}`. A run is one undo step and is rolled back when it
fails; a plugin only reads the document unless its manifest asks for `write`, may be limited to
some commands, and can never touch files, other documents, the undo history, dialogs or other
plugins. A headless MCP session starts with no plugins: import them first. `plugins.runLast` runs
the last plugin command again.

A plugin that shows a panel (API 2) can be used headless too: `plugin.ui {id?}` returns plugin
`id`'s open panel, or without `id` the one opened last (`{plugin, command, title, controls,
values}`, or null; several plugins can have panels open at once), `plugin.event {id, control, value?}`
presses a button or sets a field as a click would (the plugin is called back; one undo step;
returns like `plugin.run`, with the updated `panel`), and `plugin.close {id}` ends the session.
Plugin settings are kept per plugin with the preferences (in a headless session, for the session).

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"plugin.run","params":{"id":"org.figcraft.examples.swatch-grid","command":"panel"}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"plugin.event","params":{"id":"org.figcraft.examples.swatch-grid","control":"palette","value":"Forest"}}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"plugin.event","params":{"id":"org.figcraft.examples.swatch-grid","control":"generate"}}}}
```

Widgets (API 3 and 4, layers on the canvas a plugin draws) are driven the same way: `widget.insert
{plugin, x?, y?}` puts one on the page (centred in the view without a position) and returns `{id,
plugin, state, targets, output, logs, calls, fuel}`; `widget.click {id, target}` clicks one of its
`targets` as a click on the canvas would (the plugin redraws it; one undo step; returns the same);
`widget.list` lists every widget in the file with its plugin, page, state and targets. With plugin
API 4 a widget can have editable text fields and a property menu (both listed with it, as `fields`
and `menu`): `widget.setText {id, field, value}` sets a field as typing in it would (the value,
at most 1,000 characters, goes into the state under the field's name and the plugin redraws; one
undo step), and `widget.menu {id, item, value?}` uses a menu item (a toggle's `value` is `true` or
`false`, by default the opposite of now; a colour's is one of its options). With API 5 a widget's
callback can open its plugin's panel: `plugin.ui` shows it (`command` is `widget`) and
`plugin.event` uses it, the plugin redrawing the widget in the same undo step. A widget's state is
layer data, so it is saved, undone and synced with the file.

```json
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"widget.insert","params":{"plugin":"org.figcraft.examples.counter"}}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"widget.click","params":{"id":12,"target":"increment"}}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"widget.list","params":{}}}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"widget.setText","params":{"id":12,"field":"label","value":"Votes"}}}}
{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"widget.menu","params":{"id":12,"item":"big"}}}}
```

Plugins from a `figcraft-server`'s plugin directory ([`plugins.md`](plugins.md#plugin-directories)):
`plugin.directory.list {server?, query?}` lists the latest version of each plugin with the
permissions it asks for (`access`, `commands`), its size and SHA-256, and `installed` / `update`;
`plugin.directory.install {id, version?, confirm: true, sha256?}` downloads it, checks the SHA-256 and
installs it for the session (an agent must pass `confirm: true`, after showing its user the
permissions: without it nothing is downloaded); `plugin.directory.publish {path | plugin, server}` and
`plugin.directory.unpublish {id, version?, server}` need the server's key in `server`
(`ws://host:port/?key=…`).

```json
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"plugin.directory.list","params":{"server":"ws://127.0.0.1:47900/"}}}}
{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"plugin.directory.install","params":{"id":"org.figcraft.examples.swatch-grid","confirm":true}}}}
```

### Scripts

`script.run {code, maxOperations?}` (MCP: `run_script`) is the write-by-code tool: one call runs a
[Rhai](https://rhai.rs) script (a small pure-Rust language, so the browser build has it too) with
loops, conditions, functions and reads. The whole script is one undo step and rolls back entirely
when it throws, when a command it calls fails, or when it runs out of budget. `dryRun: true` runs it,
reports what it would change (`wouldChange`, `created`, `deleted`) and undoes it.

Host functions:

- `cmd(id, #{params})` / `cmd(id)` runs any engine command (`list_commands`) and returns its
  result as a map, array or value. A failing command stops the script with its error; `try { } catch
  (e) { }` handles it and that command leaves nothing behind.
- `find(#{filters})` returns the ids `node.find` finds as an array (`limit` defaults to and is at
  most 1000; more matches than come back is an error, never a silent cut).
- `get(id)` returns `node.get` of a layer as a map.
- `log(text)` (or `print`) adds a line to `logs` (200 lines of 1000 characters at most).

The last expression is the result `value`. Layer ids are integers; maps are `#{x: 10, name: "A"}`.

```
// five cards in a row
for i in 0..5 {
    cmd("node.create", #{type: "frame", name: "Card " + i, x: i * 220, y: 0, width: 200, height: 120});
}

// recolour every layer named Button, skipping hidden ones
let n = 0;
for id in find(#{name: "Button"}) {
    if get(id).visible != false {
        cmd("node.set", #{ids: [id], props: #{fills: [#{type: "solid", color: "#2563EB"}]}});
        n += 1;
    }
}
n
```

The sandbox has no modules (`import`), no `eval`, no clock and no files: scripts cannot call the
commands plugins cannot (`file.*`, `doc.*` except `doc.list`, `app.*`, `plugin.*`, `script.*`,
`command.batch`, undo and redo, ...) nor pass a `path` to the commands that read or write a file.
Budgets: `maxOperations` (default 200000, at most 5000000;
Rhai counts each expression and statement), 10000 commands, arrays of up to 1000 elements, maps of
up to 250 entries, strings of 1 MB, call depth 32, `code` of 100 KB, and 20 seconds spent in commands
(a script that loops over a large file runs slow commands: past 20 s each one fails with a message to
run fewer; the one budget that depends on the clock). An error reads `script error at
line 3, column 5: <message>` followed by that line of the script and the logs written before it, and
says nothing was changed.

### Mermaid diagrams

`board.fromMermaid {mermaid, parent?, x?, y?, direction?}` (MCP: `generate_diagram`) draws Mermaid text on a
board file. Write the Mermaid yourself from a description; the command only parses and draws it. The
result is one section named "Diagram" (or the sequence diagram's `title`) holding board shapes; the
connectors are page-level board connectors attached to the shapes, so moving a shape re-routes its
lines. `subgraph` blocks become nested sections around their members.

- **Flowchart:** `graph`/`flowchart` with `TD`/`TB`/`LR`/`RL`/`BT`. Shapes: `A[text]` rectangle,
  `A(text)` and `A([text])` rounded, `A((text))` ellipse, `A{text}` diamond, `A[(text)]` database,
  `A[[text]]` predefined process, `A{{text}}` hexagon, `A[/text/]` and `A[\text\]` parallelograms; quoted
  labels and `<br/>` work. Links: `-->`, `---`, `-.->`, `-.-`, `==>`, `===` (longer runs too), labels as
  `-->|text|`, `-- text -->`, `-. text .->`, `== text ==>`; chains `A --> B --> C`. Dotted links are
  dashed, thick links 4 px, open links have no arrowhead. A link from a node to itself is skipped with a
  warning.
- **Sequence diagram:** `participant`/`actor` (with `as`), `->>` and `-)` (arrow), `-->>` (dashed
  arrow), `->` and `-->` (no arrowhead), `Note over A,B:`, `Note left of A:`, `Note right of A:`,
  `title`, `autonumber`. Lifelines and messages are connectors on free points, so they do not follow a
  participant you move later. `loop`, `alt`, `opt`, `par` and the other blocks are errors.
- **ER diagram:** entities with `NAME { type name PK }` blocks, relationships `A ||--o{ B : label`
  (`||`, `|o`, `o|`, `}o`, `o{`, `}|`, `|{`; `..` is dashed). Cardinality is written into the label as
  `label (1 : 0..N)`.
- **Layout:** layered: cycles are broken by depth-first search, ranks by longest path, order by
  barycentre sweeps with subgraph members kept together, fixed spacing. An edge across several ranks can
  pass behind a node in between; a subgraph whose box meets a foreign node adds a warning.
- **Unsupported:** styling (`style`, `classDef`, `class`, `linkStyle`, `click`, `:::class`) is ignored and
  listed in `warnings`; anything else outside the subset (`&` in links, `--x`/`--o` ends, node `@{}`
  attributes, other diagram types, sequence blocks) is an error of the form `line N: <why>: <the line>`. At most 200
  nodes, 500 edges and 100 KB of source.

```json
{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"generate_diagram","arguments":{"mermaid":"flowchart LR
  A[Start] -->|go| B{Ok?}
  B -->|no| A
  B --> C((End))"}}}
```

### Import HTML

`import.html {html | path, parent?, x?, y?, width?}` (MCP: `import_html`) turns a static page or
fragment into layers, so an HTML mockup, a style sheet built from tokens or one card of a page can be
edited instead of redrawn. It never fetches anything and never fails on input it does not understand:
what it cannot represent is skipped and named once in `warnings`, for example
"property transform is not supported (ignored)", "tag <video> is not supported (drawn as a
placeholder rectangle)", "media query `print` is not supported (skipped; ...)" or "selector a:hover is not
supported (rule skipped; ...)".

- **Parsing:** a small tolerant HTML parser (optional end tags, void elements, raw-text `style` and
  `script`, character references) and a hand-written CSS parser. `<style>` blocks and `style`
  attributes apply with the cascade: `!important`, then the style attribute, then specificity, then
  source order; selectors are tag, `.class`, `#id`, `:root`, `*`, the descendant combinator and the
  structural pseudo-classes `:first-child`, `:last-child` and `:nth-child(n)` with a plain number;
  `@media (min-width: n)` / `(max-width: n)` (px, em or rem, joined by `and`, optionally after
  `screen`) apply when they hold at the viewport width option and are skipped when they do not,
  any other query is a warning; custom properties (`--x`, `var(--x, fallback)`) inherit.
- **Layout:** block flow is a vertical auto layout frame (block children fill the width, an
  inline-block hugs it). `display: flex` is an auto layout frame in the flex direction with `gap`,
  `justify-content`, `align-items`, `flex-wrap` and `flex-grow` (`row-reverse` and `column-reverse`
  reverse the items). `width` and `height` in px, % (of the width the parent offers) and em fix the
  size; `min-`/`max-` become the layer limits; `box-sizing` decides whether padding adds to a width.
  Margins become a transparent frame with padding around the layer; `margin: 0 auto` centres it.
  `align-items: stretch` (the default) makes boxes of a flex row fill its height. A row that hugs
  its height cannot be filled, so once the layers exist the row is fixed at its tallest child's
  height and the boxes fill it (wrapping rows and bare text are left alone).
- **Grid:** `display: grid` is a grid auto layout frame. `grid-template-columns` and
  `grid-template-rows` take px (and em, rem), `fr`, `auto`, `repeat(n, ...)` and `minmax(a, b)`
  (read as `b`); `gap` / `column-gap` / `row-gap` are the grid gaps; `grid-column` and `grid-row`
  take a line number, `span n`, `a / b` and `a / span n` (negative lines, names and
  `grid-area` are warnings). Items fill their cells unless `justify-items` / `align-items` says
  otherwise; without a row template the rows are implicit and grow with the items. In a grid that
  hugs its height the items hug theirs. `repeat(auto-fill | auto-fit, ...)` and percentage tracks
  are read as `1fr` with a warning.
- **Positioning:** `position: absolute` inside a parent that is positioned (`relative`,
  `absolute`, `fixed` or `sticky`) takes the box out of the flow as an absolute child placed from
  the parent's edges: `top` / `left` from the top left, `right` / `bottom` from the far edges once
  the parent's size is known (a hugging parent included), `left` + `right` (or `top` + `bottom`,
  or `inset`) give the size when none is set, and the constraints follow the edges used. Offsets
  are in px, em or rem. Without an offset on an axis the box sits at 0 there. An absolute box with
  no positioned parent, `position: fixed` and offsets on `position: relative` boxes are warnings
  and the box stays in the flow.
- **Text:** runs of text and inline elements become one text layer with the collapsed white space,
  `<br>` as a line break and ranges for bold, italic, colour, size and underline. An inline element
  with a background, border, padding or side margin, an `<img>`, an `<svg>` and a button are laid out
  as boxes in a wrapping row. List markers are not drawn.
- **Paint:** `background-color`, a simple `linear-gradient(angle | to side, stops)`, `border` (all sides
  or per side, solid, dashed, dotted), `border-radius`, `box-shadow` (drop and `inset`), `opacity`,
  `overflow: hidden` (clip) and `visibility: hidden`.
- **Images:** `data:` URIs of raster images and of SVG. A remote `src`, a data URI that cannot be read,
  `<video>`, `<canvas>`, `<iframe>`, form controls and so on become grey placeholder rectangles of
  the size the page gives them.
- **Bounds:** 2 MB of input, 5000 layers (`truncated: true` and a warning when the page is longer),
  nesting 100 levels deep, 100 distinct warnings.

```json
{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"import_html","arguments":{"html":"<div style='display:flex;gap:16px;padding:24px;background:#fff'><div style='flex:1;padding:16px;border:1px solid #ddd;border-radius:8px'>One</div><div style='flex:1;padding:16px;border:1px solid #ddd;border-radius:8px'>Two</div></div>","width":800}}}
```

### Developer Mode

- **Pages as React + Tailwind:** `inspect.code {id, language: "tailwind"}` writes a layer tree as a
  React function component styled with Tailwind CSS v4 utilities and no stylesheet. Auto layout
  becomes `flex`/`flex-col`/`gap-*`/`p-*` on the 4px spacing scale, fixed-width auto layout frames
  and text become fluid (`w-full max-w-[960px]`; as wide as the frame: `w-full`) and a frame's
  fixed height a minimum, per-side strokes become `border-b` and the like, and instances are
  inlined with their overrides (component code is `language: react`), except instances whose component
  is connected to code (`codeConnect.set`/`codeConnect.import`, React): those are their snippet, e.g.
  `<Button variant="outline">{"See examples"}</Button>`, with each import once at the top. A design
  system mapped to shadcn/ui this way exports pages that use the project's own components. Bound variables become theme
  utilities (`bg-accent`, `rounded-card`, `text-muted`) that `variable.export {format: "tailwind"}`
  declares: `@import "tailwindcss";` and an `@theme static` block (every token is emitted, also those only read through `var()`) named by namespace (`--color-*`,
  `--radius-*`, `--text-*`, `--spacing-*`, `--font-*`; a number's namespace and unit come from what
  layers bind it to), other modes on `[data-<collection>="<mode>"]`. With `mobile: <frame id>` (the
  same layer names, mobile layout) the code is mobile first: the mobile frame's classes, the
  desktop frame's that differ behind `lg:` (a mobile `max-width` is dropped as the phone's own width,
  unless desktop has the same cap: a fixed-size layer such as a badge keeps `max-w-[48px]` at every
  width), and layers only on desktop `hidden` plus `lg:flex`
  (auto layout frames) or `lg:block` (other layers).
- **Component code:** `inspect.code {id, language: react|leptos|vue|swiftui|compose|arkui|flutter|uno}` on a component,
  a component set or a variant writes the component as a reusable unit: React (TSX) with a props
  interface, Leptos with a `#[component]` function (`#[prop]` defaults, `view!` markup), Vue as a
  single-file component (`<template>`, a `<script setup>` with `defineProps` and its defaults, a
  `<style scoped>`; a slot layer is Vue's own `<slot>`, so it takes no prop), SwiftUI
  with a `View` struct, Compose with a `@Composable` function, ArkUI with a `@Component` ArkTS
  struct (`@Prop` parameters, `@BuilderParam` for swaps and slots), Flutter with a `StatelessWidget`. Its component properties are the
  parameters, with their defaults: variant properties become string unions (React, Vue) or enums,
  booleans become flags around the layers they show, text properties strings, instance swaps views
  (`React.ReactNode`, Leptos `ViewFn`, `AnyView`, a composable lambda, an ArkUI builder, a `Widget`) and slots
  optional content.
  Every variant of a set shares one definition; in React, Vue and Leptos the other variants'
  differences become CSS rules on `data-*` attributes. A Vue template holds no arbitrary
  expressions, so what React writes as a braced expression has its own spelling there: text is
  `{{ prop }}`, a boolean property's layer carries `v-if="prop"`, and a binding is
  `:prop="value"`. On an instance (or a layer tree containing
  instances) each instance is a call passing only the values it changes, e.g. `<Button
  state="Hover" label="Buy" />`, `<Button state=ButtonState::Hover label="Buy" />`,
  `<Button state="Hover" />`, `Button(state:
  .hover, label: "Buy")`, `Button(state = ButtonState.Hover, label = "Buy")`, `Button({ state:
  ButtonState.Hover, label: "Buy" })`, `Button(state: ButtonState.hover, label: "Buy")`. Names are escaped and
  unique (keywords get a suffix, `default` → `defaultValue`, Rust's `type` → `type_`; Leptos names
  are snake_case, Dart enum members lowerCamel; names that would shadow framework types get one too, `Text` → `TextComponent`). `inspect.componentCode
  {id?, language?}` returns the parts: `{component, name, set, properties: [{name, param, type,
  default, value? (instances)}], definition, usage? (instances)}`.
- **Uno C# Markup:** `inspect.code {id, language: uno}` (aliases `csharp-markup`, `cs-markup`) writes the layer and its subtree as a
  `UserControl` class (file-scoped `namespace MyApp;`, the class named after the layer plus `View`, internal) whose constructor builds the
  tree with Uno C# Markup (`Uno.Extensions.Markup`) and ends with `Content = root;`. Each element is a local with fluent property setters;
  its children are added with `parent.Children.Add(child)` or `parent.Child = child`, never the fluent `.Children(…)` / `.Child(…)`,
  whose load time doubles with every level of nesting. A frame with horizontal or vertical auto layout is a Toolkit `AutoLayout` that takes
  the box itself (`Background`, `BorderBrush`, `BorderThickness`, `CornerRadius`, `Opacity`) with `Orientation`, `Spacing`, `Padding` (less
  the stroke weight unless the layout includes strokes; where a side would go negative the border sits behind the layout in a `Grid`),
  `PrimaryAxisAlignment`, `CounterAxisAlignment` and `Justify`; space around and evenly are written as space between, baseline alignment
  is a `// not mapped: …` note. A wrapping layout is a Toolkit `FlexPanel` (Uno Toolkit 10 or later; `using Uno.Toolkit.UI;`) with
  `Direction`, `Wrap(FlexWrap.Wrap)`, the gap as `ColumnGap` in a row (`RowGap` in a column) and the cross gap between lines as the other
  one (left out where space between makes the gaps), `Padding`, `JustifyContent` (`FlexJustify`), `AlignItems` and `AlignContent`
  (`FlexAlign`: the cross alignment, or space between when the lines are spread; left out at the default `FlexStart`); the panel has only a
  `Background`, so a frame with a stroke or rounded corners puts a `Border` with its box behind the panel in a `Grid`. A filling child is
  `.FlexPanel(grow: 1, alignSelf: FlexAlign.Stretch)`. The children
  that ignore the layout take no place in its lines and keep their paint order: each goes with the child in the lines that paints just
  under it (below them all, the lowest), which becomes a `Grid` in its place in the line (taking its attached calls) holding that child
  and a `Canvas` over it (under it for the lowest) with the other at `.Canvas(left:, top:)`, its offset from that child; a `LayoutUpdated` handler on the `Grid` keeps it where its
  constraints put it in the frame as sized now (right, bottom and centre move it, left-and-right, top-and-bottom and scale also size it;
  a text keeps its half-leading), less where the `Grid` sits in the panel, when the lines reflow. With no child in
  the lines they go in a `Canvas` over the panel, both in a `Grid`, each with a handler of its own that keeps it to its constraints against that canvas (in slot content too). Slot content passed in is placed the same way; a wrapping slot always
  has the `Canvas` over its panel, and content placed on a canvas (`Canvas.Left` set) goes there instead of in the lines. Children are sized per axis: fixed writes `Width` /
  `Height`, hug writes none, fill stretches with `.AutoLayout(primaryAlignment:, counterAlignment:)`, `MinWidth` / `MaxWidth` / `MinHeight`
  / `MaxHeight` go on the child; a child that ignores the layout is `.AutoLayout(isIndependentLayout: true)` at its offset as a `Margin`
  (a hugging parent with one is written at its current size), and "first on top" is a descending `.Canvas(zIndex: n)`. A grid is a `Grid`
  with `ColumnDefinitions` / `RowDefinitions` (pixels, `Auto`, whole-number stars: fractional shares are scaled up to a factor of 100 or
  rounded with a note; at most 64 tracks per axis), `ColumnSpacing` (the layout's gap) and `RowSpacing` (its cross gap), and each child in
  its cell with `.Grid(row:, column:, rowSpan:, columnSpan:)` and its alignment in the cell. A frame without auto layout, a group or a
  rectangle is a `Border` holding a `Canvas` whose children carry `.Canvas(left:, top:)`, with a stroke and children a `Grid` with the
  border behind; one `// warning:` comment above the root counts such frames. Text is a `TextBlock` (`FontFamily`, `FontSize`,
  `FontWeight`, `FontStyle`, `Foreground`, `LineHeight`, `CharacterSpacing` in thousandths of an em, `TextAlignment`, `TextWrapping`,
  `TextTrimming`, `MaxLines`, `TextDecorations`; case is applied at run time; style runs are `Inlines` of `Run`s); an explicit line height
  moves it down by the half-leading `(L - (ascent + descent) / upem * size) / 2` of the face FigCraft draws with (a top padding and a
  negative bottom margin in a panel, the offset in a `Canvas`), so the code depends on the fonts installed where `inspect.code` runs;
  with the family missing it is a note; a line height below the font's natural height keeps `LineHeight` and adds `LineStackingStrategy.BlockLineHeight`, with no shift. Vectors, booleans and shapes are a
  `Microsoft.UI.Xaml.Shapes.Path` with `Data("F1 M …")` (`F1` non-zero, `F0` even-odd; at most 5,000 elements), one solid `Fill` and one
  solid `Stroke`; gradients, several fills or strokes, effects and bigger outlines are an `Image` on `ms-appx:///Assets/<name>.png` with a
  comment to export it. Image fills are an `ImageBrush` on `<name>.png` (names lowercase ASCII, unique in the snippet; the files are not
  written). Shadows, blurs, blend modes, masks, gradients beyond the first stop, pattern fills, stroke alignment other than inside,
  corner smoothing and arcs are `// not mapped: …` comments. A component (or set) is a `public sealed partial class Card :
  UserControl` whose constructor takes its properties as optional named parameters: text `string`, boolean `bool`, a variant
  property a `public enum CardSize { Small, Large }` (component and property name), an instance swap a `FrameworkElement?` that
  defaults to its component (`icon ??= new HeartIcon();`), a slot a `Func<IEnumerable<FrameworkElement>>?` whose elements replace
  the slot layer's own children (`if (content is not null) … else …`). Bound layers read the parameter: `.Text(title)`,
  `.Visibility(showDot ? Visibility.Visible : Visibility.Collapsed)`, and the swapped element in place of the nested instance.
  An instance is `new Card(title: "Buy")`, passing only the values it changes (slot content as a lambda that builds the elements
  and returns them, `() => { …; return [badge]; }`); in a layer tree it is placed like any element and its layers are not spelled
  out. A parameter that is a C# keyword is written verbatim (`@event`), a class that would hide a WinUI type the code uses takes
  `Component` (`GridComponent`), and locals never take a parameter's name. `inspect.componentCode {language: uno}` returns the
  same parts as for the other languages; `inspect.code` on an instance writes its call as a comment above the namespace, since
  no statement may come before a file-scoped namespace.
- **Code connect:** link a component (a variant links its set) to the code component it is built
  as, per language (`react`, `leptos`, `vue`, `swiftui`, `compose`, `arkui`, `flutter`, `uno`, `raw`; Uno's import path is a C#
  namespace, `importPath: "Acme.Ui"` giving `using Acme.Ui;`, its default template `new AcmeCard(title: {title})`): `codeConnect.set {id?, language?, importPath?,
  name?, template?}` (undoable; fields left out keep their value; the defaults are the generated
  name and a call passing every property) → `{component, language, code, unknown}`. Templates are
  text, never executed: `{property}` (its name or parameter name) is the instance's value escaped
  for the language (React and Leptos keep the markup's braces, so `size={size}` gives
  `size="Large"` and `disabled={disabled}` gives `disabled={true}`; a Vue binding takes an
  expression, so `:size={size}` gives `:size="&quot;Large&quot;"` and `:disabled={disabled}` gives
  `:disabled="true"` — the string keeps its JS quotes as entities, and a static attribute
  (`size={size}`) takes plain text; a
  component swap is the component itself, `:icon={icon}` giving `:icon="Icon"`; a string that needs
  escapes keeps them inside the value, where the attribute's own quotes become `&quot;`; Leptos
  imports with `use
  <importPath>::<name>;`), `{property ? "a" : "b"}` inserts one of two
  strings, any other `{…}` stays as written (`unknown` lists placeholder names that aren't
  properties). Then `inspect.code` on an instance or the component returns the import line and the
  snippet instead of generated code (`connected: true`), connected instances inside a generated
  layer tree (also in a component's definition, in the content an instance puts in its slots, and
  the components a connected template's instance swaps place) are their snippet with their import
  lines once each at the top of the code, per language, and `inspect.componentCode` returns `connected: {importPath, name,
  template, import, code}` with the snippet as `usage`. Example: template `<Button
  variant="primary" icon="{Has icon ? "cart" : "none"}">{label}</Button>` with import path
  `@acme/ui` gives `import { Button } from "@acme/ui";` then `<Button variant="primary" icon="none">{"Buy
  now"}</Button>`. `raw` is for template languages used without an import, such as Blade,
  Django, ERB or Twig: no import line (`importPath` is refused), and each value goes into the
  template as plain text, with nothing escaped or quoted. `<livewire:card title="{Title}" />` gives
  `<livewire:card title="Buy now" />`. A new raw link's template is `<Name prop="{prop}" … />`. In
  `inspect.code {language: raw}`, a layer that isn't connected in raw comes back as HTML + CSS, and
  `inspect.componentCode` doesn't take `raw` (a template has no component definition).
  `codeConnect.remove {id?, language?}` (no language: all). `codeConnect.export
  {path?}` → `{text, links}` (or writes the file): `{version: 1, links: [{component, language,
  importPath, name, template, source?, values?, notes?}]}`, sorted, meant to live in the code
  repository as `figcraft.connect.json` (writing a file that's there keeps its other top-level keys
  and the links of components this design doesn't have, so several designs can share one file; a
  file there that isn't a connect file it can read is left alone and the export refused); `codeConnect.import {json | path}` → `{linked, warnings}` links each
  entry to every component or set with that name (one undo step; at most 5,000 links and 4 MB;
  templates up to 4,000 characters, names 100, import paths 300; invalid entries, a malformed `values`
  among them, are skipped with a warning). A link can also say where the code component lives (`source`, a path inside the
  repository), what a property's design values are called in code (`values`:
  `{"Variant": {"Primary": "primary"}}`, so `{Variant}` renders `primary`; a value without an entry
  keeps its design name; `{Variant ? "a" : "b"}` still reads the design's value) and `notes`, through `codeConnect.set`, the file and the Inspect tab.
  `codeConnect.list {ids?, unmapped?, root?}` → `{components: [{id, name, type, mapped, properties,
  links: [{language, importPath, import, name, template, snippet, source?, sourceFound?, values?,
  notes?}]}], mapped, unmapped}` answers which code component each design component is; with `root`
  it says whether each `source` exists there. `get_node` lists a component's links as `codeLinks`. In the app, the Inspect tab's
  Connect to code section edits them in the Code section's language, with a live preview and a
  Connected badge. An editor extension isn't needed: agents and editors read the same snippets
  through this server. Plugins whose manifest asks only for `read` also run from the Inspect tab,
  with their panels (`plugin.ui`); their callbacks can only read.
- **Dev resources:** links for developers (docs, code, tickets) on any layer, each a URL and a
  name. `devResource.add {id?, url, name?}` → `{id, index}` (no name: the URL without its scheme,
  `www.` and a trailing slash; no page title is looked up), `devResource.edit {id?, index, url?,
  name?}`, `devResource.remove {id?, index?}` (no index: all of the layer's own), all undoable, and
  `devResource.list {id?}` → `[{name, url, index? (its own), from? (the layer it comes from)}]`: an
  instance lists its own, then its main component's and that component's set's (read-only); a
  layer inside an instance shows its main layer's and takes none of its own. URLs must be `http://`
  or `https://` with a host, without spaces or control characters, at most 2,048 characters; names
  are clipped to 200 characters; a layer holds at most 32 links. Links are data: never fetched or
  opened by the engine (the app opens one when it is clicked). `get_node` and `inspect_document`
  list them as `devResources`; the Inspect tab lists, adds, edits and removes them.
- **Measurements kept on the canvas:** distances a developer leaves on the canvas for everyone.
  `devMode.addMeasurement {from? (default the first selected layer), to?, side?}` → `{from, index,
  lines}` places one between `from` and `to` (a layer on the same page), along one side of `from`
  (`side`: `top`, `right`, `bottom` or `left`: that side's length) or, with neither, to the layer
  around `from`; `devMode.removeMeasurement {from?, index?}` → `{removed}` (no index: every one
  starting from the layer); both undoable. `devMode.measurements {page?, id?}` → `[{from, fromName,
  index, to?, toName?, side?, labels, lines: [{x0, y0, x1, y1, label, dashed}]}]` lists those on a
  page (default the current one; `id`: only those from or to that layer), with their lines in page
  space measured from the layers' current bounds, so they follow the layers. A measurement is
  stored on the layer it starts from (`get_node` lists them as `measurements: [{to} | {side}]`),
  saved with the file and synced; the same two layers are measured once (either way round), a
  layer starts at most 64. One whose other layer was deleted or moved to another page isn't listed
  or drawn (an undo brings it back); a copy keeps the side measurements and those to layers copied
  with it. In the app, Developer Mode draws them with the hover redlines, and the Inspect tab lists them
  (with nothing selected, every one on the page), selects a measurement's layer on a click, removes
  one with −, and places new ones from its Add measurement menu.
- **Annotations:** notes for developers on any layer, each with optional pinned properties that
  Developer Mode shows with their current values (and the style or variable behind them).
  `annotation.add {id?, label?, properties?}` (a note, pinned properties or both; returns `{id,
  index}`), `annotation.edit {id?, index, label?, properties?}` (`properties` replaces the list),
  `annotation.remove {id?, index?}` (no index: all of the layer's), all undoable, and
  `annotation.list {ids? | id? | page? ("all")}` → `{annotations: [{id, name, index, label,
  properties: [{property, label, value, token?, color?}]}]}` (`value` is null when the layer doesn't
  have that property). Pinnable ids: `width`, `height`, `top`, `left`, `rotation`, `opacity`,
  `cornerRadius`, `direction`, `gap`, `padding`, `alignment`, `fontFamily`, `fontStyle`,
  `fontSize`, `lineHeight`, `letterSpacing`, `textAlign`, `fill`, `stroke`, `strokeWeight`,
  `effects`. A layer holds at most 64 annotations; notes are capped at 5,000 characters. They are
  saved with the file (`get_node` lists them as `annotations`); instances don't inherit their
  main's annotations and keep their own across main edits. In the app the Inspect tab draws them
  as callouts beside their layers and edits them in its Annotations section.
- **Annotation categories:** every annotation can have a category, drawn as the colour of its
  callout: the defaults are Development, Interaction, Accessibility and Content, and a file can add
  its own. `annotation.add` / `annotation.edit` take `category` (an id or name; `null` clears it)
  and `annotation.list` returns `category: {id, name, color}` and filters with `{category: id |
  name | "none"}`. `annotation.categories {}` → `{categories: [{id, name, color, count}]}`;
  undoable `annotation.addCategory {name, color?}` → `{id}` (a new one takes the first unused
  colour), `annotation.editCategory {id, name?, color?}` (rename, recolour; ids stay) and
  `annotation.removeCategory {id}` (its annotations stay, uncategorised). Names are unique (ignoring
  case), up to 64 characters; at most 64 categories. Files keep the list only once it differs from
  the defaults (old files open with the defaults). In the app, with nothing selected, the Inspect
  tab filters the callouts by category and edits the categories (colour, name, delete, add); each
  note has a category menu.
- **Screen sizes:** a file has no breakpoints, so the designer states what happens at other sizes and
  agents read that rather than guess. Undoable `responsive.set {ids?, viewport, group?}` marks frames
  or sections as the `mobile`, `tablet` or `desktop` version of a design (`null` clears the mark;
  `group` names the design, and `null` goes back to each frame's name). Undoable `responsive.rule {id?,
  text}` adds a note to the **Responsive** annotation category, making the category if the file lacks
  it; the note keeps to `annotation.add`'s limits, and pages are refused. Developer Mode makes both
  edits, as it does annotations. `responsive.list {}` → `{versions: [{group, frames: [{id, name, viewport,
  width, height, page}]}]}`, narrowest first; with `ids` or `id`, what is stated about those layers,
  the layers above them and those inside them: `{explicit, versions, rules: [{id, layer, text}],
  truncated?}` (`truncated`: too many layers to read every rule). Nothing is inferred from names or
  sizes, and stored values that aren't one of the three versions are ignored. `design_context` gives
  the same for its target under `responsive`. Marks are layer data (`figcraft.viewport`, `figcraft.viewportGroup`), so they save and sync
  with no change to the file format. In the app, a frame's or section's Inspect tab has a **Screen sizes** section.
- **Ready for dev:** frames at the top of a page or section, and sections, carry a handoff status
  (`node.set {devStatus: none|readyForDev|completed}`; other layers are refused a status).
  `inspect.readyForDev {status?: readyForDev|changed|completed|any, page?}` lists them across pages
  (or on one page) in page and layer order: `{items: [{id, name, page, status, changed}]}`
  (`changed`: ready for dev and edited since). The Inspect tab sets the status of the selected
  frames and, with nothing selected, lists them with a status filter (Ready for dev, Changed,
  Completed, Any status; changed ones carry a Changed badge; click one to go to it, or its focus
  button to open it in the focus view). In the app's Developer Mode the canvas only inspects: presses
  select (and pan, and comment), never move, resize, draw or edit text and vectors, and the menus
  and shortcuts refuse commands that edit the design (Developer Mode's own annotations, statuses, dev
  resources, measurements, code connections and comments still work); choosing a drawing tool in
  the toolbar goes back to the design, and the layers panel only selects and expands. Commands sent over MCP or the control channel aren't affected.
- **Compare changes:** when a layer marked Ready for dev first changes (it turns "Changed"), the
  file keeps a copy of it and everything in it as it was just before that edit (saved in the
  `.figcraft` file only while there is a change; resolving the change, marking it again, another
  status or deleting it drops the copy, so the next change compares with that state).
  `dev.compare {id?, version?, show?}` → `{id, name, changed, snapshot, added, removed, modified,
  truncated, version: {id, name, time} | null, changes: [{id, name, type, change: added|removed|changed, depth, layers, properties?: [{section,
  property, before, after, text}]}]}`: layers matched by id, added and removed ones listed as a
  whole (`layers` counts what's inside), changed ones with their properties formatted like Inspect
  (`width 120 → 136`, `fill #FF0000 → #E03030`, `text “Welcome” → “Hello”`, `parent Badge → Screen`,
  `order 3 → 1`, `component Card → Card 2`, auto layout, typography, strokes, effects, corner radius,
  opacity, visibility, name), nested layers and instance contents included. `snapshot: false` means
  the frame changed before copies were kept (an older file). `show: true` opens the compare view in
  the app: before and now side by side (or overlaid with a slider), changed layers outlined (added
  green, changed orange, removed red), the list of changes and Resolve change. With `version` (an id
  from `version.list`) any top-level frame or section, ready for dev or not, is compared with that
  saved version instead (a layer the version doesn't have was added as a whole); the compare view
  picks it at the bottom (Compare with: When marked ready, or a version; a frame that isn't ready
  for dev compares with the newest version), and `ui.set {devCompareVersion}` sets it.
- **Focus view:** `dev.focus {id? | direction: next|previous}` → `{id, name, page, index, count}`
  shows one top-level frame or section alone on the canvas (fitted, selected, other layers neither
  drawn nor hit), switching page when needed; `direction` steps through the ready-for-dev frames
  across pages, wrapping around. `dev.unfocus {}` ends it, as do Escape (once the frame or nothing
  is selected), leaving the page or deleting the frame. The app shows a bar with the frame's name
  and status, Compare changes, previous / next and exit; `inspect_ui` reports `devFocus`.

### Effects

`component.playground {id?, properties? {name: value}, language?, path?, scale?}` tries a component
with other variant, boolean, text (and instance-swap) property values on a copy and returns its
properties with their values, its code and, with `path`, a PNG of it. The document doesn't change.

`style.bind {style, field, variable?}` binds a variable inside a shared style (no `variable`:
unbinds): `fill` or `fills/<i>/color` and `fills/<i>/stops/<j>/color` on a paint style,
`effects/<i>/<color|radius|spread|offsetX|offsetY|startRadius>` on an effect style,
`layoutGrids/<i>/<size|count|gutter|offset>` on a grid style, `fontSize`, `lineHeight`,
`letterSpacing`, `fontWeight` (numbers; a weight picks the family's face nearest it and sets the
`wght` axis of a variable font), `fontFamily`, `fontStyle` (strings; a bound weight and a bound style
name replace each other) on a text style. Each layer using the style shows the
field in its own modes and stays linked; `style.list` gives a style's `bound` map.

`effect.add {ids?, type? | effect?}` adds an effect (`dropShadow`, `innerShadow`, `layerBlur`,
`backgroundBlur`, `noise`, `texture`, `glass`) with its defaults, or the full `effect` object;
`effect.set {ids?, index, effect}` replaces one. A layer paints its drop shadows first, then its
fills, inner shadows, children and strokes (strokes draw over inner shadows), with layer blur,
noise and texture over the result. A group has no outline of its own: its inner shadows are cast
from around what its layers draw together, over them, and its background blur and glass show
through the outlines of its layers.

- **Blurs** (`layerBlur`, `backgroundBlur`) are uniform (`{"radius": 8}`) or progressive:
  `{"type": "layerBlur", "blurType": "progressive", "startRadius": 0, "radius": 24, "startOffset":
  [0.5, 0], "endOffset": [0.5, 1]}` ramps the radius linearly from `startRadius` at `startOffset` to
  `radius` at `endOffset`, points in the layer's unit box (0–1 across and down, like a gradient's
  handles; before the start and past the end the radius stays). Radii above 10,000 draw as
  10,000. In the app, the Design panel's blur row picks Uniform or Progressive, and while a
  progressive blur's settings are open its start and end points are handles on the canvas.
  Generated CSS leaves progressive blurs out (CSS blurs are uniform); Inspect lists the ramp.
- **Exports:** PNG, PDF and SVG draw the same pixels as the canvas. PDF and SVG keep layers vector
  and embed images for what vectors can't show: background blur and glass (from what lies under
  the layer: on the page in PDF, among the exported layers in SVG), layer blur, noise and texture
  in PDF; noise grains (an image over the vector layer), texture and progressive layer blur (the
  layer whole) in SVG, where uniform layer blur and shadows stay SVG filters.
- **PDF for print:** a bleed grows each page by that much on every side and shows what lies past
  the frame there (the frame's fills reach out to the bleed edge with gradients and images in
  place, its children are clipped to the bleed instead of the frame, nothing is drawn past it);
  a page of one frame is trimmed to the frame's box (its shadows go into the bleed). Crop marks
  (at the trim's corners) and bleed marks (at the bleed's) are 0.25 pt hairlines 18 pt long,
  starting 3 pt outside the bleed, in registration colour. MediaBox is the sheet, BleedBox the
  trim grown by the bleed, TrimBox the frame. CMYK converts every colour (fills, strokes, text,
  gradient stops, images and rasterised effects) from sRGB with `K = 1 − max(R, G, B)`,
  `C = (1 − R − K) / (1 − K)` (M and Y alike), deterministic and profile-free: the file is
  DeviceCMYK without an output intent, because embedding one needs a CMYK ICC profile and none
  ships with FigCraft. Soft masks stay RGB (they aren't printed) and transparency groups blend in
  RGB, as the PDF writer declares them.

### Brushes and pen pressure

- `stroke.brush {ids?, preset, spacing?, sizeJitter?, rotationJitter?, scatter?, seed?}` draws a
  layer's stroke with a brush (`preset: null` back to a plain stroke; a layer without a stroke gets
  a black one); `node.set {brush}` takes the same (a preset id, an object or `null`) and `get_node`
  shows `brush`. Stretch brushes bend one shape along each subpath: `taper`, `ink`, `ribbon`,
  `bristle`. Scatter brushes drop copies along it every `spacing` stroke weights (default 1.5; at
  most 5,000 copies a path): `dots`, `stars`, `confetti`, `leaves`, varied by `sizeJitter` (0–1),
  `rotationJitter` (0–1, up to half a turn) and `scatter` (0–4 weights off the path), repeatably
  from `seed`. The stroke weight sets the brush's size and a width profile scales it along the
  path. Brushes draw on the canvas, in PNG, SVG and PDF (as filled outlines) and `vector.outlineStroke`
  flattens them; dashes don't apply to brushes.
- **Pen pressure**: the Pencil records pressure into the stroke's width profile (up to 32 points by
  length; medium pressure, 0.5, draws the stroke weight, from a tenth of it to twice it); without
  pressure (a mouse) the stroke stays uniform. `pointer` takes `pressure` and, for drags,
  `pressureTo`. `tool.pencilBrush {preset?, …}` sets the brush new Pencil strokes get (`null`
  clears it; no `preset` reads it). The desktop app reads pressure from pen input on Windows; in the
  browser from stylus touch events that report a force; macOS and Linux tablets report none.

### Selection colors

`selection.colors {ids?}` returns `{colors: [{paint, style, variable, targets}]}` across the
selection and its descendants, deduplicating overlapping roots. Only visible solid and gradient
paints are listed; masks and boolean operands are omitted. Styles and variables distinguish
otherwise equal paints. Each target is `{id, fills, index, range}`; `range` is null for a node
paint or `[start, end]` in character offsets for an effective text-range fill.

Pass the returned target list to:

- `selection.setPaint {targets, paint}` to replace only those slots (same paint syntax as `fill.set`).
- `selection.selectColor {targets}` to select their distinct owning layers, without a document undo step.
- `selection.applyColorStyle {targets, style}` to apply a document paint style. As with `style.apply`,
  this replaces the matching node's entire fill/stroke list and links the style. Text ranges copy
  resolved paints and keep their typography, without a paint-style link.
- `selection.bindColorVariable {targets, variable}` to bind a document color variable (id or name)
  to those solid fill and stroke slots, as `variable.bind` does with `fills/<i>/color` or
  `strokes/<i>/color`. A color style on the list and an earlier binding of the slot are removed.
  Text ranges with fills of their own take the variable's value in the layer's modes, without a
  binding. Gradients and other variable types are refused; scopes only filter what the Selection
  colors row's style picker offers, as for `variable.bind`. With `library` (an enabled library's id,
  name or path) the variable is one that library publishes, copied in linked and read-only in the
  same undo step, as `selection.applyColorStyle` does with a library style.
- `selection.detachColor {targets}` to unlink the color style and the color variable of those
  slots, keeping their values.

Keep the targets fixed throughout a live interaction. A color becoming equal to another color
must not add slots to the gesture. Invalid or missing targets fail atomically. Direct paint edits
detach bindings on changed paint values (opacity alone keeps the color binding); a text-range edit preserves the node bindings other
characters still inherit. Each mutating command is one undo step (an interaction can group them).

### Colour contrast

`inspect.contrast {id, at?}` reads what the colour picker's contrast row shows: the WCAG 2 ratio of
a layer's fills against the nearest solid colour behind it (a layer painted below it, its frame or
the page). The fills are composited by their alpha, paint opacity and layer opacity first; `at` (a
character index) reads a text range's fill and size. It returns `{ratio, color, backdrop, text,
needed: {AA, AAA}, passes: {AA, AAA}}`: `ratio` rounded down to two decimals, `color` the fill as it
shows, `text` `normal`, `large` (24 px, or 18.66 px at weight 700 or more) or null for a layer that
isn't text. Text needs 4.5:1 at AA and 7:1 at AAA (large text 3:1 and 4.5:1); other layers 3:1 at
both levels. When there is no single colour to compare (a gradient, image or blend mode in the fills
or behind the layer, or characters in different colours) it fails instead of guessing. It changes
nothing.

### Paint, effect and layout grid lists

A layer's fills, strokes, effects and layout grids are lists kept **bottom first**: index 0 paints
first, the last one is on top (the Design panel lists them the other way round, topmost first).

- **Reorder:** `fill.move`, `stroke.move`, `effect.move` and `grid.move {ids?, from, to}` move one
  item (one undo step for every layer given; out-of-range or equal indices change nothing, negative
  or fractional ones are refused). The item keeps everything (an image fill its image, scale mode
  and adjustments, a gradient its stops and handles), and a paint, effect or grid style linked to
  the list is unlinked (the list no longer matches it). In the app, drag a row by its grip (the
  empty strip left of its fields); a line shows where it lands.
- **Variable bindings follow their items** when a list is reordered or an item removed
  (`fill.remove`, `stroke.remove`, `effect.remove`, `grid.remove`); a removed item's bindings go
  with it. Binding fields (`variable.bind {field}`): `fill` / `stroke` (the first paint's colour) or
  `fills/<i>/color` / `strokes/<i>/color`, `effects/<i>/<offsetX|offsetY|radius|startRadius|spread|color>`,
  `layoutGrids/<i>/<size|count|gutter|offset>` (number variables; count is kept to 1–1000, size and
  gutter are never negative). Moving a bound paint rewrites its key (`fill` becomes `fills/2/color`).
- **Instance properties:** `variable.bind {ids: [instance], field: "componentProperties/<name>",
  variable}` drives a boolean property from a boolean variable and a text property from a string
  variable (other types are refused); the value follows the variable's modes like any binding, the
  binding follows renames of the property, and deleting the property, resetting the instance or
  detaching it drops it. The instance's properties panel offers the same with its variable button.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"fill.move","params":{"ids":[2],"from":0,"to":2}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"variable.bind","params":{"ids":[5],"field":"layoutGrids/0/gutter","variable":"gutter"}}}}
```

### Ruler guides

`guide.add {vertical, offset, frame? | page?}` (returns `{index}`), `guide.move {index, offset, …}`,
`guide.remove {index, …}` and `guide.clear {…}` edit the guides of the current page, another
`page`, or a top-level `frame` (frames, components and instances on the page or in a section;
nested frames are refused). A frame's guides are in its own coordinates: they move with the frame,
span only it, are copied with it and snap the layers inside it. A frame moved into another frame
keeps its guides, but they stop showing, snapping and measuring until it's top-level again. On a
rotated frame they run along its own axes, and the layers inside it snap to them (and to their
siblings and the frame's edges) along those axes, keeping whole pixels in the frame's coordinates.

`guide.select {index, frame? | page?}` selects a guide (and deselects the layers; `{}` deselects
it), as clicking one does in the app; `guide.remove {}` without an index removes the selected one
(the context menu's Remove guide), and removing another guide keeps the selected one selected.
While a guide is selected and no layer is, Delete removes it,
the arrows across it nudge it (Shift: the big nudge) and Escape deselects it. In the app, a guide
dragged out of a ruler and dropped on a frame becomes the guide of the top-level frame there, along
the frame's axis nearer the ruler's; Alt-dragging a guide drops a copy, and holding Alt while
dragging one shows its distances to the nearest edges inside the frame it crosses (the frame
selected before the drag, else its own).

Layout grids: a columns or rows grid with a fixed width (left, centre, right) and a `count` of 0 is
Auto, as many as fit (a stretched grid shows at least one); grids don't show or snap on a frame
turned off 0°.

### Measuring, the Scale tool, arc handles and selecting

- **Measure** (what Alt/Option-hover shows): `measure.distances {ids? (default the selection), to?
  (a layer; default the selection's parent)}` returns `{lines: [{x0, y0, x1, y1, label, dashed}]}`
  in page coordinates, between bounding boxes (several layers by their union, rotated ones by
  their bounds): one box inside the other measures to each edge, boxes apart measure the gaps
  (`dashed` lines extend a gap line to a box it passes beside), overlapping boxes measure between
  matching edges. `measure.padding {id? (an auto layout frame or a child)}` returns `{frame, lines}`:
  the frame's padding and the gaps between neighbouring children (what Shift+Alt-hover shows).
  With `pointer`, `alt: true` hovers measure (add `cmd` for nested layers, `shift` for padding) and
  `alt` drags show live distances to the neighbours; `inspect_ui` reports them under
  `tool.overlay` (`guides`, and `measure_box` for the box measured to).
- **Duplicating at a spacing**: a copy Alt-dragged off a layer with `pointer` snaps to that layer
  too (its edges, centres and equal spacing). `edit.duplicate {ids?, dx?, dy?}` without `dx`/`dy`
  repeats the last duplicate's page offset while its copies are what it duplicates (and still the
  selection), measured when it runs: Alt-drag or duplicate and move a copy, then each
  `edit.duplicate` steps out the next one as far again. Copies placed by an auto layout set no
  step; explicit `dx`/`dy` always win.
- **Scale tool** (`tool.scale`, K): dragging a selection handle with `pointer` scales everything by
  one factor (sizes and positions whatever the constraints, strokes, effects, corner radii, auto
  layout spacing, min/max sizes, layout grids, guides, tiled images, text), one undo step per drag,
  about the anchor point `tool.scaleAnchor {anchor?: tl|t|tr|l|c|r|bl|b|br}` (or, when the anchor
  lies on the side being dragged, the opposite handle; `alt: true` scales from the centre), with the
  factor and pivot in `tool.overlay.scale` while dragging. Without
  dragging, `transform.scale {ids?, factor, cx?, cy?}` does the same numerically.
- **Arc handles**: with the Move tool, a single selected ellipse (at least 40 px on screen, unlocked)
  shows its arc handles, listed by `inspect_ui` under `tool.arcHandles` (`{id, sweep: [x, y],
  start, ratio}` in page coordinates; `start` once there is an arc, `ratio` once there is an arc or
  a ring). Drag them with `pointer`. **Sweep** starts inside the right edge. Dragged round the
  ellipse, it opens an arc: positive up from the right edge, negative down. It closes again back at
  the start. **Start** turns the arc and keeps its sweep. **Ratio** (the centre, or the inner edge
  halfway round a ring) drags out to make a ring, and into the gap to show the other part.
  `shift: true` snaps angles to 15° steps and the ratio to 5% steps. Each drag is one undo step
  and writes `node.set`'s `arcStart` / `arcSweep` (degrees) and `arcInner` (0–0.99). The Design
  panel's Arc fields (Start °, Sweep %, Ratio %) write the same keys; number variables bound to
  `arcSweep` and `arcInner` (`variable.bind`) hold percentages, as the fields show them, and ones
  bound to `arcStart` degrees.
  A partial arc with `arcInner` 0 and no visible fill is an open arc: its stroke follows only the
  curve (round or square caps apply, no radius lines), for spinners and progress rings. Any visible
  fill or a non-zero `arcInner` draws the closed pie or ring segment as before. There is no extra
  property; `inspect_document` shows the same `arcStart` / `arcSweep` / `arcInner` fields.
  `tool.overlay.arc` holds the readout while dragging (`{handle, label: "Sweep 75%", at}`), and
  `tool.overlay.arc_hover` holds the handle under the pointer.
- **Corner radius and star ratio handles**: a selected rectangle or frame (at least 48 px on screen)
  has a handle inside each corner, a polygon or star one inside its top point, and a star a ratio
  handle on its first inner point; `inspect_ui` lists them under `tool.shapeHandles`
  (`{handle: {kind: radius, corner} | {kind: ratio}, at}`). Dragging a radius handle along its
  corner's bisector sets `cornerRadius` (stopping where the corners meet); `alt: true` sets only that
  corner of a rectangle or frame (`topLeftRadius`…). Dragging the ratio handle sets `innerRadius`.
  One undo step per drag; `tool.overlay.shape` holds the readout (`{handle, value, at}`).
- **Font size handle**: with the Move tool (not in Developer Mode, nor while editing text or a
  vector), a single selected text (at least 16 px tall on screen, unlocked and visible) has a
  handle on the middle of its bottom edge, listed under `tool.shapeHandles` as `{kind: fontSize}`.
  Dragging it with `pointer` scales the text about its top-left corner so its bottom edge moves
  with the pointer, as `transform.scale` does (font size, pixel line height and letter spacing
  together), with the font size on whole pixels as far as every run stays within 1 to 5000; a
  move under 3 screen px from the press changes nothing; one undo step per drag, the size
  in `tool.overlay.shape`'s `value`. Without dragging, `transform.scale {ids, factor, cx, cy}` or
  `node.set {fontSize}` set it numerically.
  `node.set {pointCount}` keeps stars to 3–60 points; `miterAngle` (degrees, the Design panel's
  Miter angle) sets the miter limit (`limit = 1 / sin(angle / 2)`); `get_node` reports a join
  other than miter (`strokeJoin`) or a miter angle other than the default ~28.96° (`miterAngle`).
- **Select**: `select.layersAt {x, y}` lists every layer under a page point, locked ones too, front-most first with its
  depth and a `locked` flag (true when the layer or an ancestor is locked; the context menu's Select layer); `select.set`, `select.children` / `select.parent` (Enter
  / Shift+Enter), `select.next` / `select.previous` (Tab / Shift+Tab; on a board, a mind map node's next or previous sibling). With `pointer`, `cmd: true`
  clicks select the nested layer, `cmd` drags from empty canvas select the nested layers they touch,
  and `shift` drags toggle what they touch. A press on the background of a top-level frame with
  layers in it (the frame not selected) starts a marquee, as on the canvas; an empty frame
  is picked and dragged. Locked layers (selectable with `select.set`) get no handles and stay put
  when the rest of the selection is dragged. `select.all` / `select.inverse` skip hidden and locked
  layers.
- **Transform gestures**: with `pointer`, `shift` keeps proportions, `alt` resizes from the centre
  (both together too), dragging past the opposite edge flips (several layers mirror and flip);
  groups and several layers scale each layer along its own axes, keeping its rotation and flip;
  `cmd` while resizing a frame ignores its children's constraints (they stay where they are) and,
  as in every drag, turns snapping off. Moves snap to edges, centres and equal spacing (the gaps
  show in `tool.overlay.guides` with labels); with the pixel grid on, moves and resizes land on
  whole pixels. Frames, sections, components and instances always land on whole pixels of their
  parent, with the pixel grid off too and after a snap to a layer off the grid.

Tool failures come back as results with `isError: true` and a message; protocol problems (unknown
tool, malformed JSON, wrong parameter types) are JSON-RPC errors. Nothing crashes the server.
A name a tool or command doesn't take (`run_command {args}` for `params`, a step key other than
`command`, `params` and `as`, or a parameter its `list_commands` entry doesn't list, such as
`comment.list {filterr}`) is an error that lists the names it does take, never ignored; `ids` and
`id` are taken by every command.

### Parameters every command takes

`where`, `list`, `dryRun` and `keepSelection` go in the `params` of any command (`run_command`, every
`batch` step, `engine.execute`). The engine handles them first and the command runs without them,
so no command's doc lists them. A command whose own doc lists one of the names keeps its meaning
(`layer.autoName` has a `dryRun` of its own).

- `where`: an object of `node.find` filters (same keys; it searches the current page unless it has
  a `root`). The layers it finds become the command's `ids`: `{"command": "node.set", "params":
  {"where": {"type": "TEXT", "name": "label"}, "props": {"opacity": 0.5}}}` finds and edits in one
  call, one undo step. The command's result gets `matched` (a count) and `ids` (`matchedIds` when
  the command returns `ids` of its own, such as the copies of `edit.duplicate`). With no match the
  command is not run and the result is `{"matched": 0, "ids": [], "skipped": true}`, not an error.
  If `node.find` has more matches than it returns (its `limit`, 100 unless `where.limit` says up to
  10000), the call is refused and names `where.limit`: a command never acts on a truncated set.
- `list`: the name of a list saved with `list.save`; its layers become the `ids`, the result gets
  `matched` and `ids` as for `where`, and layers deleted since are left out (all gone: skipped, as
  with no match).
- `ids` (or `id`), `where` and `list` exclude each other: giving two is an error (`give ids or
  where, not both`). `command.batch` itself takes neither `where` nor `list` (put them on its steps).
- `dryRun: true` runs the command, then puts everything back exactly as a failed batch does (the
  document, selection, current page, undo and redo steps, journal and events) and returns
  `{dryRun: true, wouldChange: [ids of layers that exist before and after and differ], created:
  [ids], deleted: [ids], count, truncated, result}`, with `result` what the command returned. Lists
  are cut at 10000 ids (`truncated: true`; `count` is the full number). Only commands marked
  undoable (`undoable` in `list_commands`) can be dry-run, since only edits of the document can be
  rolled back: anything else (saving, opening, exporting, UI requests) is refused with `dryRun is
  not available for <command>`. A `command.batch` can be dry-run when each of its steps can, and `script.run` always can.
  `wouldChange` counts the layers the edit changes including what the layout then moves, and
  covers layers only (not styles, variables or pages).
- `keepSelection: true` restores the selection and the current page to what they were before the
  command, also when it fails; layers it deleted drop out of the restored selection. Use it to
  create or edit layers without touching what the person has selected.

Named lists are session state of one file tab: they are kept in memory only, not saved in the
file, not undoable, and gone when the tab closes. `list.save {name, ids?, add?}` (the layers are
`ids`, those a `where` finds, or the selection; `add: true` adds to the list instead of replacing
it) returns `{name, count}`; `list.get {name}` returns `{name, ids}`; `list.delete {name}`;
`list.all {}` returns `{lists: [{name, count}]}`. An unknown name is an error that names the known
lists.

`node.adjust {ids?, dx?, dy?, dw?, dh?, fontSize?, cornerRadius?, gap?, padding?, opacity?,
rotation?}` changes layers relative to their own values in bulk: each number is added to every
layer's current value (`dx`/`dy` move in the parent frame like `node.set` `x`/`y`; `dw`/`dh`
resize like `width`/`height`, so constraints and auto layout apply; `padding` adds to all four
sides; `opacity` is 0-1, a number above 1 a percentage; `rotation` in degrees). Layers a property
does not apply to (a rectangle's `fontSize`, a plain frame's `gap`, the `dx` of a child an auto
layout places) keep it and are listed in `skipped: [{id, why}]`. It returns `{changed: [ids],
skipped}` and is one undo step. For example, grow every button by 8 px of padding in one call:
`{"command": "node.adjust", "params": {"where": {"name": "button", "type": "FRAME"}, "padding":
8}}`.

## Resources

| URI | Content |
|---|---|
| `figcraft://document` | The active document (like `inspect_document` at depth 8). |
| `figcraft://commands` | The command catalog. |
| `figcraft://comments` | Every open comment thread on every page, as JSON. |
| `figcraft://node/{id}` (template) | One layer with children to depth 2; the link Copy link to selection copies. |
| `figcraft://command/{id}` (template) | One command's docs, e.g. `figcraft://command/layout.add`. |

## Prompts

| Prompt | Arguments |
|---|---|
| `mobile_screen` | `screen` (required), `device` (default "iPhone 16"), `brand_color` |
| `design_system` | `name`, `primary` |
| `landing_page` | `product` (required), `width` (default 1440), `accent` |
| `design_review` | `target`: selection, page or document (default "page") |
| `prototype_flow` | `screens` (comma-separated), `transition` |
| `fix_comments` | `page` (default "all"), `auto_resolve` (default "yes"), `author` (default "AI") |
| `watch_comments` | `minutes` (default 5) |
| `implement_design` | `destination`: where it goes in the code (default: ask if it isn't clear) |

Each returns a step-by-step plan naming the exact tools and commands to use and how to verify.

## Examples

Create a card with auto layout and check it:

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"create_node","arguments":{
  "type":"frame","name":"Card","x":100,"y":100,"width":320,
  "props":{"fill":"#FFFFFF","cornerRadius":16,"layout":"vertical","padding":24,"gap":12,"sizingV":"hug",
           "effects":[{"type":"dropShadow","color":"#00000026","offset":[0,4],"radius":16}]}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_node","arguments":{
  "type":"text","parent":2,"text":"Ada Lovelace","props":{"fontSize":24,"fontStyle":"Bold"}}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_node","arguments":{"id":2,"depth":2}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"screenshot","arguments":{"ids":[2]}}}
```

A component with an instance whose text is overridden (ids are the ones earlier calls returned; read
the instance's text layer id with `get_node`):

```json
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"component.create","params":{"ids":[2]}}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"run_command","arguments":{"command":"instance.create","params":{"component":2,"x":500,"y":100}}}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"type_text","arguments":{"id":7,"text":"Grace Hopper"}}}
```

Smart-selection spacing (movable siblings in rows, columns or aligned grids):

```json
{"jsonrpc":"2.0","id":"spacing","method":"tools/call","params":{"name":"run_command","arguments":{"command":"arrange.spacing","params":{"ids":[3,4,5],"horizontal":24}}}}
```

`horizontal` and `vertical` are optional page-unit gaps (at least one is required, magnitude at
most 1,000,000). The first column/row stays fixed; subsequent tracks move without changing sizes,
parents or offsets inside each track. Nonuniform gaps become uniform. Normal auto-layout flow
children, locked/hidden layers and instance internals are excluded. Interactive callers may pass
`fromGesture: true` inside an interaction to keep using its original tracks during a scrub.

Align and distribute as one undo step:

```json
{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"batch","arguments":{"label":"Tidy","commands":[
  {"command":"align.top","params":{"ids":[3,4,5]}},
  {"command":"distribute.horizontal","params":{"ids":[3,4,5]}}]}}}
```

By default (`"onError": "abort"`) the first failure rolls back the whole batch, and success
returns the raw results in order. With `"onError": "continue"` next to `commands`, a failed step's
document edits are rolled back on their own, the later steps still run, and the result is instead
one object per step:

```json
[
  {"step": 0, "command": "text.set", "ok": true, "result": {"ok": true}},
  {"step": 1, "command": "text.set", "ok": false, "error": "invalid parameters for `text.set`: step 1: node 2 is not text"},
  {"step": 2, "command": "page.rename", "ok": true, "result": {"ok": true}}
]
```

The tool call is not an error (`isError` is false) even when some steps fail. Successful document
edits form one undo step; if every step fails, none is added. Unknown commands, bad params and bad
references fail only their step, but a malformed `commands` list, an invalid `onError` or two steps
with the same `as` still reject the whole batch before any step runs. A step that has to wait for
background work makes the whole call wait, as without `onError`. A nested batch has its own
`onError`.

### Step references

A step in a `batch` can use what an earlier step returned. Give the step a name with `"as"` (next to
`command` and `params`), and `{"$ref": "name"}` anywhere in a later step's params (a value, an item
in `ids`, a nested field) is replaced by the `id` in that step's result before the later step runs.
This builds a nested tree in one call and one undo step, without guessing ids or counting steps:

```json
{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"batch","arguments":{"label":"Card","commands":[
  {"command":"node.create","as":"card","params":{"type":"frame","name":"Card","props":{"layout":"vertical","gap":12}}},
  {"command":"node.create","params":{"type":"text","parent":{"$ref":"card"},"text":"Ada Lovelace"}},
  {"command":"node.create","as":"button","params":{"type":"frame","parent":{"$ref":"card"},"name":"Button"}},
  {"command":"node.create","params":{"type":"text","parent":{"$ref":"button"},"text":"Follow"}}]}}}
```

`{"$step": n}` refers to a step by its zero-based position instead, and works in the same places;
the two can be mixed. Names are any non-empty string and must be unique within the batch.

`"field"` takes something other than the `id`: a key of the result (`{"$ref": "card", "field":
"name"}`) or a path into it, with `/` between the parts and list items by zero-based index, the way
`variable.bind` names `fills/0/color`. `edit.duplicate` returns `{"ids": [...]}`, so its first copy is
`ids/0`:

```json
{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"batch","arguments":{"label":"Copy","commands":[
  {"command":"edit.duplicate","as":"copy","params":{"ids":[5]}},
  {"command":"node.set","params":{"ids":[{"$ref":"copy","field":"ids/0"}],"props":{"name":"Card copy"}}}]}}}
```

To edit inside a copy, pass `"map": true`: `edit.duplicate` then also returns `map`, each original
layer's id (as a string, since JSON keys are strings), descendants included, paired with its copy's
id, e.g. `{"ids": [8], "map": {"5": 8, "6": 9, "7": 10}}`. Nested frames, groups and instances (and
their sublayers) are in it; a main component's copy is an instance of it, so its sublayers pair with
the instance's. So `"field": "map/6"` is the copy of layer 6:

```json
{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"batch","arguments":{"label":"Copy","commands":[
  {"command":"edit.duplicate","as":"copy","params":{"ids":[5],"map":true}},
  {"command":"node.set","params":{"ids":[{"$ref":"copy","field":"map/6"}],"props":{"text":"Copy title"}}}]}}}
```

Without `map` the result is `{"ids": [...]}` as before.

A path may start with `/`, as in JSON Pointer (`/ids/0`). A key that itself holds `/` is matched as
written before it is read as a path. A path ends at whatever value it reaches, so `"field": "ids"` is
the whole list.

These fail the whole batch, which is rolled back, with an error naming the step: two steps with the
same `as` (before any step runs); a `$ref` to a name no step has (the error lists the names there
are) or to the same or a later step; a `$step` to the same or a later step, or that is negative or
not an integer; a `field` the result doesn't have (the error names the full path and, for a list,
how many items it has); any key next to `$ref` or `$step` other than `field`. With `"onError":
"continue"` all but the duplicate names fail only their step, and so does a reference to a step that
failed (the error names both). Steps keep their positions, and references read the raw results. Only
an object holding
a `$ref` or `$step` key is a reference: text such as `"$ref card"` is left as written. Both keys are
reserved in step params: an object holding either anywhere (in plugin data or a variable value too)
is read as a reference. A step that is itself a `command.batch` is passed on as written, so the
references in its steps are to its own steps and names, not the outer batch's; the outer batch can
reach into its result list with a path (`{"$ref": "inner", "field": "1/id"}`).

#### Assertions and preview

A step `{"assert": {...}}` (in place of `command` and `params`; engine command `batch.assert`) checks
the document as the steps before it left it. When it is false the batch fails and is rolled back as
for any failed step, and the error names the step and the reason, e.g. `step 2 (batch.assert):
assertion `noOverflow` failed: 1 overflow problem(s), e.g. ... (the whole batch was rolled back:
nothing changed)`. With `onError: "continue"` only that step fails. One key per assertion; several
keys in one step must all hold. The values may use `$ref` and `$step` references.

- `noOverflow {root?, page?}`: `inspect.overflow` finds nothing.
- `noOverlap {root?, page?}`: `lint.layout` finds no `overlap`.
- `contrast {root?}`: `a11y.checkContrast` (AA) lists no failures (`root` limits it to a subtree).
- `count {where, min?, max?, equals?}`: the layers a `node.find` filter finds number within the bounds.
- `exists {where}` (at least one) and `none {where}` (zero).

`preview: true` runs the whole batch, assertions included, and rolls everything back, selection and
history too. The result is `{preview: true, rolledBack: true, results, diff}`, where `diff` is what
`doc.diff` reports for before against after (`counts`, `changed` layers with old and new values,
`added`, `removed`, `moved`; at most 50 items, with `truncated` and a note when there are more). A
failing step or assertion is still the error, so a preview also tells whether the batch would
succeed. `dryRun: true` stays the cheaper answer: ids only.

The end-to-end tests in `crates/mcp/tests/it/agent_tasks.rs` are worked examples of realistic tasks
(auto layout, a card built in one batch with step references, components and overrides, gradients
and shadows, paint styles, Light/Dark variables, align/distribute/group, boolean subtract + flatten,
export, undo/redo, drawing with tools).
