# Status-bar items

Status items sit at the bottom right of the Fogbow window. When space is tight, Fogbow moves Terminals, Background Tasks, Ports, Keep Awake, and Agent Chat into the ellipsis menu in that order. The number on the ellipsis is the number of moved items. Choose an entry to open the item's controls. If there is less room than one icon slot, Fogbow hides the entire cluster, including the ellipsis.

## Keep Awake

Click the coffee cup to choose a mode.

| Mode | When Fogbow prevents idle system sleep |
| --- | --- |
| Off | Never. This is the default. |
| While Running | While a Run, Test, or Debug session is active. |
| On | While Fogbow is open. |

The macOS assertion prevents idle system sleep. The display can still sleep, and closing the lid or choosing Sleep still works. Fogbow releases its assertion when the selected mode no longer needs it or the app quits.

## Terminals

The count combines live terminal shells and Runs that are starting or running. The tooltip and menu show the two counts separately. Use the menu to focus the Terminal or Run dock, or invoke the existing **Terminal** (⌥F12) and **Run** (⌘4) actions. [Terminal and dock bindings](settings.md#terminal-and-dock-bindings)

## Ports

Click Ports to list listening TCP ports under Fogbow's Run, Test, Debug, Terminal and File Watcher processes. The scan inspects at most 1,024 processes and shows up to 200 ports. Each row shows the port, process name, PID and source. Click a row to focus its source dock. **Open in Browser** and **Copy URL** use the Run's matching printed URL when available, or the local port URL. **Stop** is available on live Run rows.

Power Save pauses automatic scans and leaves the last count muted. Opening the Ports popover requests one scan. Automatic scans resume when Power Save ends.

## Background Tasks

The count includes index walks, language-server startup, reported language-server progress, and active file watcher jobs. Click to see what is running. A watcher row can show the project-relative file path and opens its Run console.

## Agent Chat

The bot appears after an agent session starts. It changes tint during a turn and shows the agent name and activity in its tooltip. The tooltip reports the number of agents working when several turns run at once. Click the bot to open and focus Agent Chat.

See [Agent Chat](agent-chat.md) for setup, permissions and saved sessions.

## Visibility and settings

Right-click anywhere on the status bar to show or hide each item. Fogbow saves the choice across restarts. Press ⌘, to open `settings.json` and edit the same settings with the keyboard. The Ports and Background Tasks popovers open from their status items or the overflow menu.

| Setting | Default |
| --- | --- |
| `statusBar.items.keepAwake` | `true` |
| `statusBar.items.terminals` | `true` |
| `statusBar.items.ports` | `true` |
| `statusBar.items.backgroundTasks` | `true` |
| `keepAwake.mode` | `"off"` |
| `statusBar.items.agentChat` | `true` |

[Settings reference](settings.md)
