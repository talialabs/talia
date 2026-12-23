# Settings, Devices (native)

The page `Page::Devices` (`app/src/app/device_settings.rs`, `app/src/device_settings_view.rs`,
rules in `client/src/device_settings.rs`, held against the web app by
`client/tests/upstream/device_settings.mjs`).

## What exists

- The switches "Use devices" and "Agents can use devices" (`device.configure`), with the version of
  each tool of the server's machine: running, required and installed, "Check versions", "Update".
- The server's own machine while its tools are set up or after that failed, with "Retry".
- Sources: the server's machine and each host of `deviceHosts`, with platforms and how it stands;
  add, edit, remove, "Test connection" (`device.testHost`), "Retry".
- A session without `settings:write` and a managed lock keep the controls inert. Each refusal is a
  notice that names what was not done, on the server that was asked, so it outlasts the page and a
  switch of server; a lost answer says that it may have been done.

The app itself starts nothing on a host: the server does, for a saved host, a check and a retry.

## What is missing

- Expo (EAS) and Simlock hosts.
- The web app's per-project override of the agents' access (the page is not scoped here).
- One server at a time: no columns per environment.

## Tests

`app/tests/it/device_settings.rs`, on a scripted server. Nothing was tried against a real server
or host: a check or a saved host makes the server run `ssh`.
