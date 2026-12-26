# GMinder

Outlook-style desktop reminders for Google Calendar, for Windows 11. It sits in the notification
area and pops up a list when something is due, with Dismiss and Snooze.

This is a from-scratch Rust rewrite of the original [GMinder](https://github.com/milowg/GMinder)
(© 2009 Greg Todd, later maintained by milowg). It shares the idea, not the code.

![Reminder window](docs/reminders.png) ![Alert settings](docs/settings.png)

## Installing

Put `gminder.exe` in a folder where it can stay, such as `C:\Tools`, and run it. "Start with
Windows" remembers that location, so turn it on again if you move the file. To uninstall, turn that
setting off, sign out, exit, and delete the exe and the data folder named under Security.

## Setup

You need a Google OAuth client of your own. It's free and takes about five minutes, once.
**Settings > Account** has links to each page.

1. With the Google account whose calendar you use, open
   [Personal mode setup](https://console.cloud.google.com/auth/overview/personal). Choose **Desktop
   app** as the type, give it any name, and continue. This makes a project and a client.
2. Download the client's JSON file. If you weren't offered it, look under
   [Clients](https://console.cloud.google.com/auth/clients).
3. [Enable the Google Calendar API](https://console.cloud.google.com/apis/library/calendar-json.googleapis.com).
   Check first that the new project, **personal-mode-app**, is the one selected at the top.
4. In GMinder, import the file and sign in.

If Google doesn't offer Personal mode, click **Get started** on the
[overview page](https://console.cloud.google.com/auth/overview), choose **External** as the audience
and finish the form. Create a **Desktop app** under Clients. Then click **Publish app** on the
[Audience page](https://console.cloud.google.com/auth/audience); left in testing, Google ends your
sign-in every 7 days. Google will also warn that the app isn't verified, which is expected: it's
yours.

On the first sign-in, GMinder reads the original app's `calendar.xml`, if there is one, and carries
over which calendars were on, their names, and what you had dismissed. It never changes that file.
Exit the original app once you've switched, or you'll get every reminder twice.

## Using it

| | |
|---|---|
| Click the tray icon | Small agenda |
| Double-click the tray icon | Reminder window |
| Ctrl/Shift+click, Ctrl+A | Select several events |
| Delete | Dismiss |
| Enter or double-click | Open in Google Calendar |
| Ctrl+N | Quick add, such as "Dinner with Michael 7pm tomorrow" |
| F5 | Refresh |
| Esc | Hide the window |

Alerts can be read out loud: turn on **Speak** under **Settings > Alerts** and pick a voice there.

A dismissed event stays gone, including any later reminders it has, unless it's moved to a new time.

Declined meetings, working locations and all-day events are listed but don't alert, unless you turn
them on under **Settings > Alerts**. An all-day event with a pop-up reminder of its own still alerts
for that reminder.

## Security

- The Google sign-in, the OAuth client and the saved events are encrypted with Windows DPAPI, for
  your Windows account only. Access tokens are never written to disk.
- Sign-in uses the system browser with PKCE, a random `state`, and a one-time listener on
  `127.0.0.1`.
- It asks for two permissions: read the calendar list, and read and write events. Quick add needs
  the second one. GMinder itself never changes or deletes an event.
- Only `https` links are ever opened, and event links must be on `google.com`.
- The windows are local pages with a strict content security policy. They can't load anything from
  the network, and each may only call the commands listed for it in `capabilities/`.
- Alert sounds can't come from a network path, which would leak Windows credentials.

Data is in `%LOCALAPPDATA%\io.github.ksarnelli.gminder`.

## Building

Needs [Rust](https://rustup.rs) with the MSVC build tools. There's no Node, npm or Tauri CLI step,
and no installer: the result is a single exe with everything built in.

```powershell
cargo build --release              # target\release\gminder.exe
cargo test
cargo run --features demo          # made-up events; no account, network or saved data
```

[CHANGELOG.md](CHANGELOG.md) lists what changed, [DECISIONS.md](DECISIONS.md) why it's built this way,
and [CLAUDE.md](CLAUDE.md) how to test and release it.

| | |
|---|---|
| `src/model.rs` | Events and the reminder rules, with no I/O |
| `src/google.rs` | Sign-in and the Calendar API |
| `src/app.rs` | State, the reminder clock, syncing |
| `src/windows.rs` | Windows, links, start with Windows |
| `src/store.rs` | Settings and encrypted files |
| `src/legacy.rs` | Carrying over from the original app |
| `ui/` | The pages: plain HTML, CSS and JavaScript |
