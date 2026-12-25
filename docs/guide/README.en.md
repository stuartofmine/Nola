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
2. In **Models**, add an API connection or select a local model that is ready to run. For an API, enter the endpoint, model ID and required credentials. Save, select it in a new chat and send a greeting to check connectivity.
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

## Connect a phone to a computer

[Watch the native Mac sharing control](../demos/mac-host.gif). The demo uses loopback for a local check. A phone needs a reachable address.

1. On the Mac, open **Settings → Connection → Share this Mac**. Choose the permission mode and turn on sharing. Wait until the service is ready and copy the connection information.
2. On iPhone or iPad open **Settings → Models → Host**. On Android open the Host connection under **Settings → Models**. Paste the connection information or enter the address and token separately. Verify and save.
3. In chat select that Host and one of its models. Android also lets you select **Use** to set the default for new chats. Ask for the top-level workspace filenames to verify the location.
4. Turn off sharing on the Mac when finished. Signing out in a browser ends that Web session only. Review each Host separately if you use several.

On a phone, `127.0.0.1` points to the phone itself. Use the reachable address shown by the sharing screen on a trusted network. For access across networks, use a protected tunnel or HTTPS. Keep local-trust endpoints off the public internet. Keep tokens out of chats, screenshots and issue reports.

In direct mode you can also use enabled device tools. For example, grant the relevant health permissions on the device, enable the source in the conversation and ask “Summarize steps and sleep over the past seven days. Mark missing dates.” Coverage depends on the platform, available records and permissions. Missing data is different from zero. Check the scope before sharing health information with a remote model.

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
