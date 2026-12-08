# Agent Chat

## Open a chat

Open a trusted project folder and choose **Agent Chat** from the Command
Palette (⇧⌘P). The tool window opens in the right dock by default. After a
session starts, the bot appears if the Agent Chat status item is enabled.
Click it to return to the chat. If space is tight, choose **Agent Chat** from
the overflow menu.
[Status-bar visibility and overflow](status-bar-items.md#visibility-and-settings)
[Folder trust](getting-started.md#folder-trust-and-the-language-server)

Open **Agents Settings…** in the Command Palette to choose Claude Code,
Gemini CLI, Codex through its ACP adapter, or a custom ACP agent. Set an
executable path to override discovery, or enter the command and arguments
for a custom agent. When Fogbow shows an install command for a missing
agent, use **Copy** to copy it. Apply the settings before starting a session.
[Agent settings](settings.md#agents)

## Send a prompt with context

Type a prompt and press Enter to send it. Press Shift-Enter to add a line.
Use **Stop** to cancel an active turn.

Fogbow attaches the current project file when available. Click × on its chip
to omit it, or type `@` and pick a project file to attach. To send an editor
selection, select the text and use **Ask Agent About Selection** (⌃⌘A),
then write and send the prompt from Agent Chat.

Clean file attachments send project-relative paths. An unsaved buffer or a
selection can send its text as part of the prompt. In rendered replies,
fenced code blocks tagged with a supported language or file extension get
syntax highlighting within the view's Markdown size limit.

## Review tool requests and edits

Set **Ask** or **Full access** per agent for new sessions. In **Ask** mode,
Fogbow shows requests the agent sends for approval. The agent's own allow
rules still apply. In **Full access**, Fogbow can approve requests
automatically. ACP file operations handled by Fogbow still check that paths
are inside the project and can refuse writes to files with unsaved edits.

Choose **Allow** or **Reject** on a tool request. For a proposed edit, review
the preview or use **Open Diff** when available. Choose **Accept** or
**Reject** to respond. For a multi-file request, **Accept All (N Files)** in
the diff approves the whole edit. If a file has unsaved changes, acceptance
is disabled.

## Reopen a session

Click the session title in the chat header to pick a previous session for
the project. Choose **Continue** when offered to reconnect to the saved
agent session. A session that cannot be resumed opens as a read-only transcript.
Use **New session** (+) in the header to start another chat.

Fogbow stores recent transcripts locally under `agent-chat/v1` in its
application support directory. It keeps up to 50 sessions per project and
up to 2,000,000 bytes per transcript. Tool output, edit diff bodies and
agent process diagnostics are excluded from the saved transcripts.
