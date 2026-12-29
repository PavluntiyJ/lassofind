# Security policy

Please report vulnerabilities privately: open the repository's **Security** tab
and choose **Report a vulnerability**. Do not open a public issue for them.

Include the app version, the system and the steps to reproduce. This is a
volunteer project, so replies can take a week or two. Only the latest release
gets fixes.

## What the app touches

- **The screen.** A frame is taken only when you ask for a capture and is kept
  in memory. On Wayland, except when KDE gives the app direct access, the
  desktop portal writes a temporary file. The app deletes it right after
  reading it.
- **The network.** The selected area goes only to the engine you choose, and
  recognised text only to the translator you choose. There is no telemetry and
  no server of our own.
- **A loopback server.** To hand an image to your browser, the app serves one
  page on `127.0.0.1` with a random token. It answers once and expires.
- **Engine pages in the results panel** are remote sites in separate webviews.
  A way for such a page to call the app's commands is a vulnerability we want
  to hear about.
