# Mobile manual test script

The hands-on test for the iPhone app, run before every TestFlight build that changes mobile behaviour. It sits beside the [README](README.md) because the people who change the app read that file first; it is not on the docs site, which is for users. Automated tests (`make test-mobile`, `make test-ui-mobile` and the server and Tauri suites) cover the logic. This script covers what they cannot: the real WKWebView, the real host, the real network, the Keychain and the system sheets.

Results of a run (a table, screenshots, the defects filed) go in the PR or issue that asks for the run, not in this file.

## Set up

1. **Phone.** `make ios-sim-build ios-sim-run` for the simulator (see the [README](README.md#build-for-the-ios-simulator)); a TestFlight build for a real phone. The simulator has no camera, no cellular and a Keychain that does not behave like a device's, so rows marked **device** below need a phone.
2. **Host.** A desktop dev build on a throwaway user so nothing touches real data: `make dev ARGS=--new`. The launcher prints the sandbox path, the Vite port and the debug port. Never use `ARGS=--clean`: it deletes every dev sandbox on the machine, including other people's.
3. **Project.** A throwaway git repo with at least one commit, added to the sandboxed desktop (`git init`, commit, then **Add repository**). Give it no remote unless a row says otherwise: the script never opens a real pull request.
4. **Agent turns cost money.** Use tiny prompts ("reply with the word ok"). The whole script needs about three turns: one for **Chat**, one that makes the agent ask a question, one **New task** with **Plan first**. Do not start a factory, a review round or anything unattended.
5. **Same network.** The phone and the host on one network. In the simulator they share the Mac's network.
6. **The pairing file is shared.** The sandbox from `--new` does not isolate `~/Library/Application Support/claudette-server/server.toml` (#1258): sharing from a dev build rotates the real install's pairing token and adds your test phone to its paired devices. Revoke the test device when you finish (**Revoke** in the Share modal), and never use **Reset pairing** from a dev build.
7. **Which host is mine?** Several dev builds can run at once. The Share modal shows the port it serves on (7683 by default); confirm the listener belongs to your build before pairing, or the phone pairs with someone else's.

**Driving the simulator.** `xcrun simctl` covers launch, terminate, install over the old build, `openurl`, `io screenshot`, `ui <udid> content_size ...` and `privacy`; it cannot tap. Taps, typing and the accessibility tree (VoiceOver labels) come from an XCUITest runner: a throwaway Xcode UI-testing target that attaches to `dev.claudette.mobile` with `XCUIApplication(bundleIdentifier:)`, built with `xcodegen` and run with `xcodebuild test -destination 'platform=iOS Simulator,id=<udid>'`. `app.debugDescription` prints the web view's accessibility tree. Keep it out of the repo (`.scratch/`). Two traps: `typeText` aborts the whole test when no field has focus, so check `app.keyboards.count` first; and a label query matches the first element, so prefer exact labels (a "Pair" query hits the "Pair with Claudette" heading). Sheets close by choosing an option or by their hidden **Close** button, which is 1 point wide.

Desktop-side checks below use the app itself, the `claudette` CLI (`claudette workspace list`, `claudette chat ...`) and, for a dev build, the `claudette-debug` skill. The Rust log is the terminal running `make dev`.

For each flow: **Steps**, **Expect** on the phone, **Desktop** what to confirm on the host.

## 1. Pair (QR and code)

*Steps.* On the desktop open **Share this machine**; the modal shows a QR code and a `claudette://host:7683/<token>` string.
- QR (**device**): on a fresh install tap **Scan QR code**. iOS asks for the camera the first time. Scan.
- Code: tap **Enter a code instead**, paste the string, tap **Pair**.
- Try a bad string, a used string (pair twice with the same token) and **Hide the code field**.
- Deny the camera, then tap **Scan QR code** again.

*Expect.* The phone shows **Pairing…**, then the Inbox. A bad or used string shows an error and stays on Pair. With the camera denied the message says **Claudette cannot use the camera** and offers **Open Settings** and the code field. The code field does not capitalise or autocorrect what you paste or type. The camera is never asked for before **Scan QR code** is tapped.

*Desktop.* The Share modal lists the new device and shows a fresh QR code (the token is single use). A second phone using the old string is refused. **Revoke** on the device makes the phone say **{name} no longer accepts this phone** with **Pair again**.

## 2. Inbox

*Steps.* With an agent waiting on you (flow 5) and one running, open **Inbox**. Then: background the app for 30 seconds and bring it back; send a prompt from the desktop while the phone is open; stop the desktop's server (quit the desktop, or turn **Share this machine** off) and watch; bring it back.

*Expect.* **Needs you** and **Running** sections with counts, and the tab badge shows the number that need you. Items arrive within a few seconds without pulling to refresh, and again on foreground. When the host drops the banner reads **Reconnecting to {name}…** with a try count, then **{name} is not reachable.**, the list stays (it does not blank) and shows **Last updated {time}**. When the host returns the banner clears and the list refreshes. Empty is **All clear**.

*Desktop.* The question or plan the phone shows is the one on the desktop's chat. Answering on the desktop removes it from the phone's Inbox.

## 3. Workspaces

*Steps.* Open **Workspaces**. Check **Active**, **Recent**, **Archived**. Swipe a row, and open its **⋯** menu. **Stop** a running agent, **Archive** an idle workspace, **Restore** it. Tap a row.

*Expect.* One line of state per row (**Running**, **Asks a question**, **Plan ready**, **Idle**…). Stop and Archive ask first. The row opens its chat. Without an agent running there is **Nothing is running** under Active.

*Desktop.* Archive removes the worktree on disk and the desktop's sidebar moves the workspace; Restore brings it back. Stop ends the agent.

## 4. Chat

*Steps.* Open a workspace's chat. Change the model with the model chip (**Model** sheet). Send "reply with the word ok". Attach nothing. Try the **Plan on** / **Plan off** toggle. While the agent works, tap **Stop agent**. Scroll back up and send again.

*Expect.* The message appears at once, the reply streams, **Working…** shows while it runs and the send button returns afterwards. The model chip shows the chosen model. The composer stays above the keyboard and the safe area. A failed send says **Not sent** and keeps the text.

*Desktop.* The same message, model and reply are in the desktop's chat for that workspace. Stop on the phone stops the run.

**Photos** (in **New task**, flow 11): **Add photos** opens the system picker; up to four photos; **Remove** works; a 4 MB photo or an SVG/HEIC is refused with the reason; the note about location metadata is visible.

## 5. Question sheet

*Steps.* Make the agent ask a question with options, for example "ask me which of two colours to use with the AskUserQuestion tool, then stop". When the sheet opens: close it without answering; reopen it from the chat or Inbox; pick an option and **Send**. Repeat with a question the agent marks optional (**Optional** label, **Skip**), and one with several parts (**Question 1 of 2**, **Next**). Use **Something else** to type an answer.

*Expect.* Required questions cannot be sent empty; optional ones can. Closing the sheet sends nothing and the question stays pending in the chat and the Inbox. After **Send** the sheet closes and the agent continues. If the desktop already answered, the phone says so.

*Desktop.* The agent receives exactly the chosen answer; closing the sheet changed nothing on the desktop.

## 6. Plan approval

*Steps.* Start a task or chat with **Plan on**. When **Plan ready** shows, open it from the Inbox. Read the steps. Try **Ask for changes** with a note, then on a second plan **Approve and run**.

*Expect.* The plan screen shows the plan text, the step count and any risk callouts. **Keep planning** sends your note and the agent revises. **Approve and run** starts the work. A plan someone already decided shows **Already decided**.

*Desktop.* The plan card on the desktop resolves the same way. The agent's permission mode after approval matches what the desktop would do.

## 7. Permission allow and deny

On the desktop, permission cards are Codex approvals only: ordinary Claude tool permissions are decided at once from the session's permission level. So this flow needs a Codex session that asks for approval.

*Steps.* In a Codex workspace ask for something that needs approval (for example a file write outside the worktree). Open it from the **Inbox** (**wants to use {tool}**, **Allow once** / **Deny**) and from the chat. Do each of allow and deny once.

*Expect.* The card names the tool or command. **Allow once** continues the run; **Deny** stops that action. Both disappear from the Inbox. A phone whose role cannot decide shows **View only**.

*Desktop.* The approval resolves as if decided there; the agent log shows the decision.

## 8. Changes

*Steps.* From a workspace's **⋯** menu open **Changes** on a workspace with edits and commits. Read **Files**, tap a file, move through hunks (**Next hunk**). Open **Commits** and **Checks**. Tap **Comment** and send. Tap **Open PR**.

*Expect.* A file list with +/- counts, a unified diff with added, removed and unchanged lines readable at the default text size, the commit list, and for a repo with no remote **No source host** under Checks. **Comment** sends a chat message that quotes the hunk with its path and line range (**Comment sent to the chat.**). **Open PR** on a repo without a remote fails with the host's error and opens nothing; the sheet keeps its fields.

*Desktop.* The comment appears in the chat as a quoted hunk. No pull request exists. **Do not create a real pull request**: for a repo with a GitHub remote, stop at the sheet and mark the create **needs owner**.

## 9. New task

*Steps.* **Workspaces → New task**. Pick a repository and model, switch **Plan first** on, type "reply with the word ok", attach a photo, **Start**.

*Expect.* A workspace is created and the chat opens with the message sent. A phone role below Operator sees **Starting a task needs more access**.

*Desktop.* A new workspace in that repo, with the message, the photo and the chosen model.

## 10. Factories

Needs a host with factories. Without one the tab is absent (a headless server or older desktop) or shows **No factories yet** (a desktop with none).

*Steps.* Open **Factories**. With a factory: open it, read the stage counts, budget, **Needs you** cards and runs in flight. Decide an approval (**Approve merge**), a lead's ask (**Done**, **Reply**) and a review-loop ask (**Run another round**, **Accept as is**, **Take over**). Pair as a Viewer and open the same screen.

*Expect.* Counts match the desktop. Deciding marks the card **Sent**; a decision already made says **Already decided** and refreshes. A Viewer sees the cards read-only. Offline keeps the last data and says when it was loaded. At the largest text size nothing is clipped or overlapping.

*Desktop.* The decision shows on the factory; nothing else changed. **Do not decide a real merge**: use a factory made for the test, or mark it **needs owner**.

## 11. Usage

*Steps.* **Usage**: switch **Today** and **30 days**; read cost, sessions, success, tokens, **By model** and **Plan limits**.

*Expect.* Totals equal the desktop dashboard for the same range. Plan limits show the windows the desktop has cached or why not (**Not read yet. Open Usage on the desktop to load it.**). A role below Owner sees **Usage is for the owner**.

*Desktop.* The dashboard's Cost, Sessions and Success tiles; Analytics **Usage by model**.

## 12. Network loss and resume

*Steps.* With an agent running, (a) put the phone in airplane mode (simulator: turn the Mac's Wi-Fi off, or stop the host) for 20 seconds, then restore; (b) background the app for a minute, then foreground; (c) lock the phone for five minutes (**device**); (d) switch Wi-Fi to cellular (**device**).

*Expect.* Banners as in flow 2. A message sent while offline fails at once (**Not sent**) and is not queued behind the user's back. After the host returns, the chat shows everything the agent did in the meantime and the Inbox refreshes. After a revoke or a certificate change the app stops retrying and offers **Pair again**.

*Desktop.* The agent kept running the whole time; no duplicate message arrived when you retried a send.

## 13. Roles

*Steps.* In **Share this machine** set **New devices pair as** to Viewer, pair a second phone (or forget and re-pair), then Operator, Approver and Owner.

*Expect.* Viewer: everything readable, nothing decidable (**View only**), no Usage numbers. Approver can stop, answer and approve. Operator can start tasks, archive and open a PR. Owner can see Usage and decide factories. Buttons a role cannot use say why rather than failing silently.

*Desktop.* The device list shows each device's role.

## 14. Version skew

*Steps.* Pair with (a) a desktop older than the build, or a `claudette-server` (no inbox, no factories, no usage), and (b) this desktop. Compare what the tabs offer.

*Expect.* A missing capability hides the tab or shows **Update Claudette on your desktop** with the feature named; it never shows a spinner forever or `[object Object]`. A host without the inbox reads every workspace as idle.

*Desktop.* Version and capabilities of the host (the Rust log shows the handshake).

## 15. A relayed machine

Needs a relay, a desktop enrolled in it and the phone added to the same account.

*Steps.* On the first screen tap **Your machines over the relay**, then the desktop. Then, opening it again after each:
- (a) Send a prompt. Go back to the first screen by tapping the machine's name, and open the machine again.
- (b) Quit Claudette on the desktop while the machine is open on the phone; start it, then tap **Connect again**.
- (c) Background the app for ten seconds and return; then lock the phone for five minutes and return (**device**).
- (d) Turn on airplane mode with the machine open (**device**), wait a minute, turn it off, tap **Connect again**.
- (e) Force-quit the app and open it.
- (f) On the machines list tap **Turn off the relay on this phone**, then **Turn the relay on**.
- (g) Last: revoke the phone in the desktop's **Settings → Relay** while the machine is open on the phone.

*Expect.* The name at the top has a green dot (VoiceOver: **Connected**) as soon as the machine opens, never a lasting **Connecting**, and the Inbox and streaming replies arrive.
- (b) **Disconnected** and **{name} ended the session.** **Connect again** while the desktop is still closed shows an error and stays **Disconnected**; afterwards it connects and refreshes.
- (c) After a short background it is still connected. After a long one it either still answers, or within about five seconds says **The connection to {name} was lost.** It is never left on **Connected** with nothing loading.
- (d) Within about a minute: **The connection to {name} was lost.** What was loaded stays.
- (e) The app starts on the first screen; the machine is not reopened by itself.
- (f) No relayed machine is shown as connected; the list comes back without adding the phone again.
- (g) **this phone was removed from your account**. Nothing else changes by itself: the relay is still set up on the phone until you remove it on the Relay screen.

*Desktop.* The session disappears from the desktop when the phone leaves the machine (after up to a minute if the phone only lost the network).

## Carry-forward checks

Run these in the same session. Each ends in a result.

| Check | How |
|---|---|
| Camera permission | Device: deny on the first scan, then **Open Settings**, allow, scan again. |
| Autocapitalisation | Tap the **Pairing code** field: no capital first letter, no autocorrect, no smart punctuation. |
| Dynamic Type | Settings, Display & Brightness, Text Size at the largest, or `xcrun simctl ui <udid> content_size accessibility-extra-extra-extra-large`. Every screen: text scales inside the web view, nothing clips, the tab bar and its **Inbox** count badge ("3") stay whole, the Factories lower cards (review loop, lead) stay readable. |
| Foreground refresh | Background (open another app) and return: the connection state and Inbox refresh without a tap. |
| VoiceOver | Turn it on; on the question sheet, the reply sheet and the plan screen every control has a spoken name and the sheet is announced as a dialog. |
| Relay | Add the phone to a relay account and open a machine; send a prompt and confirm events (streaming reply, Inbox items) arrive over the relay (flow 15). Needs a relay. |
| Keychain across relaunch | Force-quit, reopen: the machine is still paired and connects with no prompt. |
| Keychain across upgrade | Install a newer build over the old one (TestFlight update, or `xcrun simctl install` over the same bundle): still paired. Then delete and reinstall: **not** paired (the Keychain item survives but the app does not use it). |
| Photo picker | **New task → Add photos**: picker opens, limits hold. |
| Appearance | The app is dark only; with iOS in light mode the launch screen and the first frame are dark. |

## What a simulator cannot prove

Camera and QR, the camera permission prompt, cellular and Wi-Fi hand-off, lock and long background suspension, a real Keychain (backup, restore, device-only), VoiceOver gestures and speech, haptics, the real photo library and its metadata, performance on a real device, and TestFlight installs and upgrades. Run those on a phone with the TestFlight build.
