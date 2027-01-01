# Using Nola

[简体中文](README.md) · [Home](../../README.md) · [Platform guides](../platforms/README.md)

## Choose where the task runs

| Goal | Use | Check first |
| --- | --- | --- |
| Ask questions or use data on your phone | Direct model connection | Model input types and device permissions |
| Work with a project on a computer | Desktop app or a phone paired with that Host | Selected workspace |
| Explore a public site or try a form | Managed browser | Chrome or Chromium on the execution machine |
| Use an existing login | Attached Chrome | Extension, local bridge and correct tab |
| Interact with a Mac app | Computer tool running on that Mac | System permissions and target window |

**The Host is the Nola service that receives and runs your task.** When you select your home Mac as the Host on a phone, the workspace lives on the Mac. Check the selected Host before you start. Two devices using the same model key still have separate local files and conversations.

## Complete your first task

1. [Download a build](https://github.com/stuartofmine/Nola/releases) for your OS and processor. Open the native app. On Linux extract the full archive, run `./nola web --host 127.0.0.1 --port 5001` and open [the Web client](http://127.0.0.1:5001) on that computer.
2. Open **Connections → Providers** on your phone or **Models** on desktop. Add an API connection or select a local model that is ready to run. For an API, enter the endpoint, model ID and required credentials. Save, select it in a new chat and send a greeting to check connectivity.
3. On the computer, choose an empty example folder as the workspace. Save the following line as `notes.txt` inside it.

   ```text
   10:00 Lin opens check-in. 09:00 Yu puts up signs. 09:30 Chuan tests the projector and microphones. Who brings the spare microphone?
   ```

4. Choose a model with tool support. Ask “Read notes.txt and put the tasks in time order in a table. Flag unassigned work. Leave the file unchanged.” If prompted, check the path before approving. Expand the execution history to verify that the read succeeded. The spare microphone should still have no owner.

[Watch the file workflow](../demos/chat.gif)

## Choose a model or executor

| Option | Setup | When to use it |
| --- | --- | --- |
| API model | Provider endpoint, API type, model ID and any required key | Direct chat from a phone or computer, with tools and images as supported |
| Local model | Compatible runtime and loaded model on the execution machine | Keep inference on that machine. Web tools and MCP services can still contact other systems. |
| ChatGPT sign-in | On the computer running Nola, choose ChatGPT in the accounts area of Models and follow the authorization flow | Eligible accounts can chat locally. This authorization is separate from an API key and Codex login. Remote Host sessions cannot reuse it. |
| External agent | Install and sign in to the CLI on the execution machine and select it in the composer | Delegate a project to a coding agent with its own account and model |

For a terminal workflow, run `nola config` to inspect the active configuration sources. For a new setup, use `nola config init`, edit the configuration and run `nola config check`. Declare the default model in that same configuration. Run `nola` from the project directory to start a conversation and `nola --resume` to continue later.

## Find your way around on a phone

| Tab | What you can do |
| --- | --- |
| Chat | Open a conversation or tap the computer icon next to New Chat to continue one from a paired computer. |
| Connections | Select **Computer** to pair or manage computers. Select **Providers** to set up API access directly, even without a paired computer. |
| Workspace | Switch between **Activity** for tasks and pending requests and **Library** for data sources, memory and knowledge. |
| Settings | Adjust preferences such as appearance and permissions. Provider configuration has moved to **Connections**. |

**Using your own API on your phone?** In the iOS or Android app, open **Connections → Providers**. Choose a provider or enter the API endpoint, key and model ID manually. Save the connection and choose that model in a chat. You can edit the same connection later to change its address or key. Saving does not send a test message.

In a browser, the connected Nola host stores the API key. Check which host you are connected to before entering it.

**Continuing a chat from your computer?** Choose **Connections → Computer**. After pairing, open **Chat**, tap the computer icon at the top right and choose the original conversation. It keeps using the project and model on that computer. You do not need to enter the computer’s API key on the phone.

## Connect a phone to a computer

First check **where you send instructions and which computer runs them**. A connection lets you use Nola on the selected computer, within that computer’s workspace and permissions.

| Goal | In Connections, choose | Where tasks run |
| --- | --- | --- |
| Use this Mac from a phone | Allow control of this Mac | Send messages from the phone. This Mac runs the tasks. |
| Use a different computer from here | Control another device | Select the other computer in the conversation. Its Nola runs your tasks. |
| Delegate a build, test or review | Pair for tasks | The other computer runs only assigned tasks. Pairing on the same network uses an eight-digit code. |

1. On the Mac, open **Connections → Allow control of this Mac** and start sharing. Choose **Phone or tablet → Create QR code and link**. In the web and Windows clients, choose **Allow control of this host**.
2. On your phone, open **Connections → Computer**. Scan the QR code, choose a photo or paste the pairing link.
3. Check that the **six-character invitation ID** matches the one on the computer, then choose **Verify and connect**. You only compare the ID. A browser also asks for confirmation when you open an invitation.
4. Wait for the computer to report the pairing. Check the computer and model in your conversation. Ask Nola to list the top-level workspace files. To remove access, revoke that device on the computer. Stopping sharing takes all connections using that service offline.

The QR code appears when the host connects to the encrypted relay. If the relay is offline, check the network on both devices and the host’s relay settings. After changing relay addresses, revoke any unused invitations and create a new one.

On the same trusted network, open **Phone or tablet → Connect on the same network** on the Mac, copy the setup, and choose **Paste link or setup** on the phone. You can also expand **Enter address and token** on your phone and enter the computer’s LAN address and access token. On a phone, `127.0.0.1` points to the phone itself.

Create a separate invitation for each device. Keep QR codes, pairing links and setups containing tokens out of chats, screenshots and issue reports. If the IDs differ, revoke the invitation on the computer and create another.

**Opened the wrong invitation in a connected browser tab?** Cancel it, then choose the option to return to your previous connection. Nola checks the original pairing again. Open a full invitation link in the browser address bar. The direct connection field accepts only a computer address.

**Did the invitation expire?** Generate a new phone QR code or link on the issuing computer and compare the numbers again.

**How do I end access?** Forgetting a computer on the phone clears the saved connection and keeps your conversations. Under **Devices and invitations**, you can revoke an individual relay pairing. Direct connections share the computer’s access token. To invalidate it, change the token and reconnect the devices that should retain access. Turning off sharing affects all connected devices.

## Choose what a chat can read

1. Open **Data sources** on the device that holds the data. Grant the system permissions you need for contacts, calendars or health records. Verify a file or website after adding it. Verify again if you move the file.
2. Open **Data sources** in your chat and enable only what you need. On the web and Windows, look in **Context** for the conversation’s data sources. If a switch is unavailable, check the reason beside it. Local-only sources cannot be shared with cloud models or paired computers.
3. If your phone connects directly to a model, you can now ask your question. With a paired computer, also allow that computer to request device tools in the chat settings and enable **Data sources**. Keep the phone online and check the scope of each request. Review the grant when switching computers.
4. Try “Summarize steps and sleep over the past seven days. Mark missing dates.” Coverage depends on the device and permissions. Missing records differ from zero values.

Nola agents dispatched from this chat can use the permitted readers within the limits of the chat, Bot and each agent’s tools. Turning off a source stops future reads. Content already in messages remains there. Choose sources separately for an automation.

If a source you enabled becomes unavailable, you can still choose **Revoke access for this chat** beside it. Restoring the file or turning on the global default will leave it off in this chat until you enable it again.

In a terminal, run `nola sessions sources <chat-id>` to view sources and usage. Run `nola sessions sources <chat-id> enable <source-id>` to turn one on. Replace `enable` with `disable` to turn it off. In the interactive terminal, use `/sources`, `/sources enable <source-id>` and `/sources disable <source-id>`.

## Continue a computer chat on your phone

1. In the iPhone or Android app, tap the computer icon at the top right of the chat list or choose **Connections → Computer → Take over a computer chat**. If this is your first visit, pair a computer first. In a paired browser, use the same icon in the chat list or open **Connections**. On a Mac, you can also select **Computer chats** beside a saved computer in **Connections**.
2. Check the computer name. Search by title, Bot, project or chat ID. For chats with the same title, compare the last update and ID. Select an **Available** chat to review it. Browsing and cancelling leave it unlocked.
3. Select **Take over chat** to send messages or respond to pending requests. The original computer keeps running tasks in its own workspace. It blurs just that chat and marks it 🔒. Other chats remain available. If someone else has control, wait for them to hand the chat back.
4. Choose **Hand back** when done. The computer reloads the latest messages. Running tasks continue. If your phone disconnects, the lock expires about a minute after the last renewal. Check the latest messages before retrying an interrupted send.

An open interactive terminal clears the screen and displays 🔒 until the chat is returned. Press Esc to exit the terminal while the phone continues working. Previously saved output and logs are unaffected.

If the chat is busy, another process may be running the task. Connect to the host running it or wait for it to finish.

## Ask a side question, export text or refer to another chat

- **Side question** — Type `/btw Will these changes affect existing data?` while the main task runs. Nola sends your question and a limited amount of recent context to the configured API model. The question runs without tools and stays out of the main chat along with its answer. Copy the answer before closing if you need it later. External CLIs and local models are unsupported.
- **Text export** — Select **Export as text** in the conversation menu. The UTF-8 `.txt` file contains the chat ID and saved messages. It omits internal reasoning, tool logs and original attachments. In the terminal interface, use `/export notes.txt`. If a file with this name already exists, choose a new name. The original file is preserved. Review the text for sensitive information before sharing.
- **Another chat’s history** — Choose **Copy conversation ID** in the original chat. In another Nola chat on the same host, ask “Read conversation `<paste ID>` and list the unfinished work.” Nola may ask for confirmation, depending on your permissions. The ID alone grants no access. Hand back the target chat first if it is locked. Both chats must permit memory access.

## Messaging channels and direct messages

Open **Settings → Messaging channels** in the Web or Windows app. After saving a channel, check that background message processing is running. To confirm delivery, send the bot a direct message from the messaging app. The default working directory applies to conversations that have no assigned directory.

With pairing enabled, an unknown sender receives a six-digit code. Check the sender and code in the channel settings before approving. The eight-digit code for collaboration nodes is separate. You can also use the CLI on the same Host. Replace the example ID and code with your own.

```sh
nola channel list
nola channel approve telegram_local 012345
```

Use `nola channel approve telegram_local sender:123456` only to grant access directly to a sender whose ID has six digits. If someone changes access while you edit, review the merged list before saving again. Removing a channel clears its credentials, permissions and pending pairing requests. The message history stays intact.

## Browser tasks

### Managed browser

Start here for public pages. No extension is required. Give Nola a URL, a goal and a stopping point. The default disposable profile normally has no access to your regular browser login.

> Open the events page I supplied. Find Sunday afternoon photography workshops. Tell me the time, venue and price. Stop before registration.

1. The tool reads a snapshot and assigns references to interactive elements. Request a labeled screenshot when the layout matters.
2. Read the page again after filtering. An unchanged control keeps its reference. A replaced control needs a new reference. If a dialog covers a button, focus moves, or the selected tab disappears, inspect the page again before proceeding.
3. Verify the result on the page. If a submission may have succeeded, check the order or message history before trying again.

[Watch the workshop search](../demos/browser.gif). The local example page ran only during recording. Saving a workshop changed the example schedule on that page.

### Existing Chrome tabs

Use this mode when the task needs an existing login. Prefer a separate Chrome profile and close unrelated tabs.

1. Install [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) on the Host computer. Open `chrome://extensions` and enable developer mode to see the actual extension ID.
2. Chrome also needs a Native Messaging host. Skip registration if already connected. For a source installation on macOS or Linux, install Python 3 and run these commands at the repository root. Enter the actual ID and adjust the port to match the Web Host.

   ```sh
   printf 'Chrome extension ID > '
   read -r extension_id
   bash apps/web/native_browser/install_host.sh --extension-id "$extension_id" --server-url http://127.0.0.1:5001
   ```

   The script registers a bridge for your user account and writes `~/.nola/native_browser_host.json`. Keep that file private. The launcher refers to the local script. Register again after moving the checkout or changing extension IDs.
3. Run the Web Host under the same user account. Click the extension icon to check connectivity. Ask “List the tabs in attached Chrome and wait.” Check the domain and title, choose one tab, then ask to read or interact with it. Supported actions depend on the extension version.
4. Close the tabs, disable the extension or stop the Host as needed. Sign out of websites separately.

## Desktop control

The `computer` tool runs on the computer hosting Nola or running the CLI. The host operating system determines the implementation, including when you connect from a phone.

**Windows** uses a bundled native worker without Python. Sign in, unlock the desktop and bring the target window forward. Ask “List windows without taking a screenshot”, then specify a unique title to inspect controls, click or type. Window captures show the visible screen region, so move overlapping windows and hide private notifications. Text search prefers accessible controls and can use Windows OCR. Check the installed OCR language pack if recognition fails. Handle elevated windows and system prompts locally.

On Windows, `open_item` accepts HTTP and HTTPS links only. Quitting an app requests that one uniquely matched window close. It never forces the process to exit. If the follow-up screenshot fails, check the result before repeating an action.

**macOS** uses native APIs in the Mac app. A terminal or Web Host uses a Python 3 helper with its own permission context.

| Goal | Example request |
| --- | --- |
| Inspect displays | “List displays and give the main screen size and scale. Skip screenshots.” |
| Find a control | “Find the search button in the TextEdit window. Tell me how many matches there are.” |
| Verify input | “Type Sunday 14:00 in this blank test document. Check the text without saving or sending.” |
| Inspect a region | “Look only at the specified upper-left rectangle on the selected display. Ask if the bounds are unclear.” |

[Watch the display query](../demos/desktop.gif)

Under **System Settings → Privacy & Security**, grant the application doing the work only the permissions it needs. Accessibility enables interaction. Screen Recording or Screen & System Audio Recording enables capture. System Events may also require Automation permission. Reopen the application if prompted. Listing displays alone does not require granting every permission.

Prefer window names and accessible controls. For multiple displays, list them first, choose an ID and refresh after reconnecting or rearranging screens. Scaled screenshot pixels can differ from logical pointer coordinates. Notifications and private content may be visible to screenshots or OCR. Close unrelated windows. Ask to skip optional screenshots when unnecessary. If an action succeeded and the follow-up capture failed, check the state before taking any further action.

### Where do I grant access for CLI, browser or phone sessions?

For macOS, check which Mac runs the action. When Web, Windows, iOS or Android connects to a Host, check permissions on that Mac. Local phone sessions have no desktop control tool.

If you started `nola` or `nola web` from a terminal or IDE, grant access to the launching app identified by macOS. If Accessibility is already enabled but clicks fail, save your work, remove the old entry and add the current app. Quit and reopen the app, restart Nola or the Host, then reconnect remote clients. Use `nola --lang en` for the English terminal interface.

### Screenshots work but clicks or typing fail

On the Mac running the action, choose **Workspace → System Access** from the Nola menu bar and find **Accessibility**.

1. Click **Open Settings**. Enable Nola under **System Settings → Privacy & Security → Accessibility**, then return to Nola to check its status.
2. If the switch is on but Nola still shows **Not authorized**, the entry may belong to another copy. Click **Reveal in Finder** to locate the running Nola.app. This is particularly useful if you have both a debug and a release build.
3. In Accessibility, select the outdated Nola entry and click **−**. Click **+**, select the Nola.app you located, and enable it. Quit and reopen that copy of Nola, then try again.

If Accessibility is active and only one app’s windows are unreadable, bring that app to the front and open a regular window before retrying.

## Limit access

- **Models and agents.** The model interprets the task. External CLI agents use their own login and model settings. Check the installation on the selected Host.
- **Experts and toolsets.** Use `@` to select a role such as technical writer or code reviewer. A toolset narrows the tools offered for the task. Leave desktop and write access off for ordinary questions.
- **Approvals.** Keep Cautious mode. Verify the machine, path, domain, application and action. Prefer one-time permission. Session grants apply to matching tools and targets. Operating system permissions apply separately.
- **Stopping.** Cancellation stops further work. Earlier clicks, edits or submissions may already have taken effect. Check before resuming.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| Chat works but no tools run | Model tool support, selected toolset, pending approvals and capabilities on the selected Host |
| Extension offline or timed out | Actual ID, bridge registration, Host address and port. Check the popup and list tabs again before repeating a write. |
| Target missing | List tabs and refresh the snapshot. Check overlays, duplicate labels, dynamic content and cross-origin frames. |
| Screenshots work but clicks or typing fail | [Check Accessibility for the running copy of Nola](#screenshots-work-but-clicks-or-typing-fail) |
| Clicks work but capture fails | Recording permission for the executing app and the selected display. Accessibility and recording are separate. |
| Files missing from the phone session | Check the chat's Host and workspace. Local phone storage and different Hosts have separate directories. |
| Unsupported database format | Stop and preserve the original database and companion files. Check the version and backup before proceeding. |

[Architecture](../architecture/README.en.md) · [Security reporting](../../SECURITY.md)
