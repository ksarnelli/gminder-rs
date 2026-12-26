# Decisions

Why GMinder is the way it is. Add an entry when a choice would be puzzling later; if one is
reversed, say so in its entry instead of deleting it. All are from December 2026.

## A rewrite in its own private repo

The original was abandoned C# and WinForms. The behavior was worth keeping, the code wasn't. The old
source is on the local `legacy` branch. The new repo is private, on a personal account.

## Tauri with plain pages

Tauri uses the WebView2 that Windows already has, so the exe is about 6 MB. The pages are small
enough not to need a framework, which also means no npm and no JavaScript dependencies to keep
patched.

## One portable exe, no installer

There was an installer at first. Everything is built into the exe, so it had nothing to do.
GMinder doesn't update itself either: for one person, copying a file is easier than keeping an
update channel secure.

## Windows are made when needed

Each window is destroyed when closed, so an idle GMinder keeps no browser engine in memory. The cost
is a short delay when one opens.

## Reminders never take focus

A reminder that pops up while you type mustn't catch the keystrokes. Windows you open yourself do
take focus.

## Your own Google OAuth client

The original had its maintainer's client built in. Using that one would tie sign-in to an abandoned
project. Google's Personal mode needs no verification and doesn't sign you out every 7 days. The
client is imported rather than built in, so the exe holds no secret.

## Permission to write events

Quick add needs `calendar.events`, which also allows changing and deleting. GMinder does neither.
The calendar list is read-only.

## Encrypted with DPAPI

Sign-in, client and events are encrypted for the Windows account, with no password to manage.
Preferences are plain JSON. The files can't be moved to another PC; sign in again there. Other
programs running as the same user can still decrypt them.

## Some events don't alert

Declined meetings, working locations and all-day events are silent by default, with a switch for
each. They stay in the list, so nothing disappears without a trace. Two details:

- A pop-up reminder set on an all-day event itself still alerts, because someone asked for it.
- That event still doesn't alert at midnight, when it technically starts.

## Voices from two lists

Windows registers speech voices in an older and a newer place, and some are only in the newer one.
Both are read and duplicates dropped. A missing voice falls back to the default, since a reminder in
the wrong voice beats a silent one.

## Solid window colors

The translucent Windows 11 "Mica" background was tried and looked washed out.

## The version shows its commit

Every build before 2.1.0 said 2.0.0, so they couldn't be told apart. About now shows the commit and
its date. It's the commit's date rather than the build's, so the same source always says the same.
