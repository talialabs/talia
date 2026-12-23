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
  switch of server; a lost answer says that it may have been done. A question about the session's
  rights that got no answer is asked again after three seconds.
- Expo (EAS) and Simlock hosts (`client/src/device_settings_clouds.rs`,
  `app/src/app/device_settings_clouds.rs`): add, edit, remove, a check of the key, the Expo project,
  and a key that is typed or read from a secret provider.

## Where a key goes

A typed key lives in the dialog's masked field (and in memory with a check or save that waits for
its answer). It goes to the connected server in private calls (`device.easAccount`,
`device.simlockIdentity`, `server.updateSettings`), which keeps it in its secret store. Nothing of
it is written on this device. The dialog and what was typed go when the page is left or the server
is switched. A saved key comes back as a marker, and sending the marker keeps it, unless the
gateway of a Simlock host changed: then the server removes the saved token or reference, and the
dialog says so. "Check token" makes the server send a token to the gateway that is typed: a typed or
newly picked one, else the saved one (by the host's id, only to its own gateway), else the server
machine's own. A server's words that repeat a typed key, whole, in part or escaped, are not shown.

The app itself starts nothing on a host: the server does, for a saved host, a check and a retry.

## What is missing

- The web app's columns for Expo and Simlock hosts across several servers.
- The web app's per-project override of the agents' access (the page is not scoped here).
- One server at a time: no columns per environment.

## Tests

`app/tests/it/device_settings.rs`, on a scripted server. Nothing was tried against a real server
or host: a check or a saved host makes the server run `ssh`. No Expo account, gateway or secret
provider was reached: those keys and answers are made up.
