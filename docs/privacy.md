# Privacy

What Aperio Desktop does with your data. In one sentence: it stays between your computer and the Aperio server you sign in to, and the people who make Aperio receive none of it.

This page is about the app. A server is run by whoever gave you its address, and they decide what it keeps.

## What stays on your computer

- **What you set up:** the address and the token of each server, and everything you share or use, in `.aperio/desktop` in your user folder. The token and any password you chose for a site are in there as you entered them, in a file only your user account is meant to read.
- **A log** of what happened, in the same folder. It has addresses in it, and no passwords. It is sent nowhere: you can read it in the app and pass it on yourself.
- **The programs that run on your computer:** to offer them for sharing, the app looks at which of them wait for connections, and asks the ones that look like a website for the title of their front page. This does not leave your computer.

## What goes to the server you sign in to

- Your token, to sign in.
- What you share: its name, its address, who may visit, and the settings you gave it. Also the name of your computer, which other people of that server see next to what it shares.
- The traffic itself: what visitors ask for and what your programs and folders answer passes through the server. That is what Aperio is for. A shared connection you chose to encrypt cannot be read by the server.
- How it is doing: the release of the app, how fast the connection is and how often it was lost, whether the program behind something answers, and how much processor time and memory the app itself uses.

The app also shows you the last requests of your visitors, with the address they came from when the server passes it on. They are kept in memory only, and are gone when the app closes.

## What goes to anybody else

- **GitHub:** when it starts and twice a day after that, the app asks `api.github.com` whether there is a new release. GitHub sees your IP address, as with any website, and learns nothing about what you share. The app of the Microsoft Store does not ask, because the Store updates it.
- **Nobody else.** The app has no accounts of its own, no analytics, no advertising and no crash reports.

The window is drawn by the browser component of your system, WebView2 on Windows and WebKit on macOS. What those report to Microsoft or Apple is up to the settings of your system and their privacy statements.

## Leaving

Signing out of a server in the app deletes what you set up for it on your computer. Uninstalling the app leaves the folder `.aperio/desktop` where it is, so that a new installation finds it again: delete the folder to remove everything. What a server has kept is for its operator to delete.

## Questions

Open an [issue](https://github.com/co3moz/aperio/issues), or report something confidential [privately](https://github.com/co3moz/aperio/security/advisories/new). A change to this page is in its [history](https://github.com/co3moz/aperio/commits/master/docs/privacy.md).
