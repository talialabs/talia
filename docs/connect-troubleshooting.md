# When a machine cannot be reached through Talia Connect

A connection through Talia Connect passes four stages:

1. **This device** reaches Talia Connect over the internet.
2. **Talia Connect** checks your sign-in and that the machine is in your account.
3. **The machine's tunnel** (a program named `cloudflared`, which talia starts) brings the request there.
4. **talia on the machine** answers.

In the app open **Settings > Environments**, find the machine and press **Details**: the stage marked × is the
one that failed, and below it stands what to try. "Probably failed" means that nobody could say where it stopped,
and that this is the likeliest place.

On the machine itself run `talia connect status`, or look at **Settings > Sharing & access**. If your terminal does
not know `talia`, it is `~/.local/share/talia-app/talia`.

After a repair you need not do anything: the app tries again by itself. **Retry now** does it at once.

## The machine's tunnel is offline

Talia Connect knows the machine, but no tunnel comes from it. Most often it is asleep or off, or talia does not run.

1. Wake the machine, and look whether it is on the internet.
2. Run `talia connect status` there. If it says that talia does not run, start it: `talia service restart`, or open
   the app.
3. If talia runs and the tunnel does not come up, read the next heading. A tunnel that has not connected for some
   minutes although the port is open is called stuck: talia then asks Talia Connect for it again by itself. If it
   stays, look in `~/.talia/userdata/logs/talia.log`, and at any antivirus or proxy that inspects TLS.

A tunnel that was only just switched on takes a minute or two.

## Port 7844 is blocked on the machine

The tunnel goes from the machine to Cloudflare over **port 7844, TCP and UDP**. A network can block that while
web pages still open.

- **Tailscale exit node:** `tailscale set --exit-node=` on the machine goes back to its own network. That changes how
  the machine is reached: an SSH or other connection to it that needs the exit node ends, so do it where you can still
  get to the machine. Or allow port 7844 on the exit node.
- **VPN or firewall, often at work:** allow port 7844 to the outside. If you may not change that, go without
  the tunnel: see [Another way to the machine](#another-way-to-the-machine).

## The tunnel works, but talia does not answer

The request came as far as the machine, and talia there gave no answer, one that makes no sense, or said that
something went wrong in it. It may be starting, or it has stopped.

1. Restart it: `talia service restart`, or quit the app on that machine and open it again.
2. Run `talia connect status`.
3. If it stays, look at the end of `~/.talia/userdata/logs/talia.log`.

## The machine's address does not resolve or answer

Talia Connect gives each machine an address of its own. It was not found, or nobody answered there in time.

1. Look whether the machine is on the internet, and run `talia connect status` there.
2. A new address can take some minutes. A network that asked for it too early may remember for about 30 minutes that
   there is none.
3. If only this one network has the trouble, its DNS, VPN or proxy is the likely reason.
4. An address that public DNS no longer has is published again: the machine notices after some minutes and asks
   for it. That can take half an hour more.
5. If the address no longer leads to the machine, link it again: switch Talia Connect off and on in
   **Settings > Sharing & access**, or run `talia connect` there.

## This device can't reach Talia Connect

The trouble is at the device in front of you, not at the machine.

1. Open any web page. A Wi-Fi that asks you to sign in first stops everything else too.
2. Switch off a VPN, firewall, ad blocker or DNS filter for a moment, and try again.
3. Try another network, for example mobile data.
4. If the message names a proxy, it is the one that is set on this device. Look whether these settings are right, and
   whether a page opens in a browser that uses the same ones:
   - **Linux:** the desktop's (in GNOME **Settings > Network > Proxy**). Where it has none, the variables
     `https_proxy`, `all_proxy` and `no_proxy` that the app was started with, also in capitals.
   - **Mac:** **System Settings > Network > Details > Proxies**: the secure web proxy (HTTPS), then SOCKS, with the
     hosts to bypass. Where neither is on, the same variables. A script that sets the proxy (PAC) is not followed.

   If it says that this computer **did not say** which proxy it uses, the settings could not be read in time. The next
   try asks again. On Linux `https_proxy` settles it.

   HTTP, HTTPS and SOCKS 5 proxies work, with a name and a password in the variables, where `#`, `/` and `?`
   have to be written as `%23`, `%2F` and `%3F`. A login with Kerberos or NTLM does not work. A machine at home or
   over Tailscale never goes through a proxy.

If only the machine's tunnel cannot be reached from here, it is the same: something on this network is in the way.

## Talia Connect itself is down

Machines that this device already uses stay in reach for up to 24 hours after Talia Connect last let the device in: at
home, over Tailscale, and from elsewhere through the machine's tunnel, if this device has used that way before. **Settings > Environments** says until when, and on the machine so do
**Settings > Sharing & access** and `talia connect status`. This needs a current talia at both ends. A new device
cannot get in. If the machine's tunnel is down too, because Cloudflare has a fault or the machine is off line, only the
addresses at home and over Tailscale work. A device that is let in this way cannot pair or
approve another one, or itself with **Pair directly**, until Talia Connect is back. Nor can it make or change a webhook
or turn a scheduled task on. It can take about ten minutes after that until the device notices.

### A computer was lost or stolen, and Talia Connect is down

**Until those 24 hours are over it can get in to your machines from anywhere on the internet**, also when you signed it
out in your account before. While Talia Connect is down you cannot sign it out there, and your machines may not have
heard of an earlier sign-out. End it at each machine, which counts at once:

- **On the machine, which always works:** `talia auth connect-device list` shows the devices, each with a code, and
  `talia auth connect-device revoke <code>` ends one. Over SSH is as good.
- Or in the app, connected to that machine: **Settings > Sharing & access**, find the computer, and press **Revoke**.
  Whoever has the lost computer can do the same with your devices. If yours was revoked, it gets in again only when
  Talia Connect is back, so use the command on the machine then.
- Or close the tunnel and end this for all your devices: `talia connect unlink` on the machine. A device that Talia
  Connect itself let in less than an hour ago can still use the addresses at home and over Tailscale until that hour is
  over. Link the machine again later with `talia connect`.

Do this also when Talia Connect is only slow, or was down for a moment: a machine that gets no answer from Talia
Connect twice within seven seconds takes it to be down. A computer that is still let in can bring that about by keeping the
machine's internet line busy. It never gets past the 24 hours. A link to a file that it asked for just before the end can
work for about an hour more.

When Talia Connect is back, sign the computer out in your account too. Otherwise it can come back on its own, unless
the machine asks for your approval of new devices.

## This device waits for approval

Nothing is broken. The machine lets a new device in only when you say yes to it.

- On a device that is already connected to the machine, open **Settings > Sharing & access** and approve the one that
  shows the same code. If the codes differ, do not approve it.
- Or run `talia auth connect-device approve <code>` on the machine.

The app asks again every few seconds, and connects by itself after the yes.

## The machine does not accept the sign-in

The session of this device on the machine has expired or was revoked, or the proof that belongs to it was refused.

- **Over Talia Connect:** press **Retry now** or **Reconnect**. If that does not help, sign out of Talia Connect in
  the app and sign in again.
- **With an address of your own:** pair this device again. `talia pair` on the machine prints a new link.
- If a reverse proxy of your own stands in front of the machine, it has to pass on the `Authorization` and
  `DPoP` headers.

## The machine is not in your account

- **Another account:** the app and the machine have to be in the same one. `talia connect status` names the
  machine's. `talia connect logout` and then `talia connect` signs it in anew.
- **Switched off there:** switch Talia Connect on in **Settings > Sharing & access** on the machine, or run
  `talia connect`.
- **Taken out of the account:** the same links it again.
- **The account is full:** an account has a fixed number of machines, and one that is switched off counts too. Take
  out one that you do not use: `talia connect unlink` there, or in the app on the page of your account.

## The clock is off

Every request has the time in it, and an old one is refused. Switch on automatic date and time on this device and on
the machine, then try again.

## One side has an older talia

The app and the machine do not speak the same version. Update the one that is named: `talia update` on the machine
([Updating](running.md#updating)), or the app on this device.

## Talia Connect returned an error

Talia Connect was reached and could not do its work. That passes in most cases: wait a few minutes, the app tries
again by itself. If it stays, [report it](#report-a-problem) with the trace id from **Details**.

## Another way to the machine

A machine can have several routes, and the app takes the next one when the first does not work. With an address in
your own network or in Tailscale the tunnel is not needed:

1. On the machine run `talia pair --tailscale`, or start talia with `--lan` and run `talia pair`
   ([Opening it from elsewhere](running.md#opening-it-from-elsewhere)).
2. In the app open **Settings > Environments**, then **Routes** at the machine, then **Add route**, and paste the
   link.

## Report a problem

Open an [issue on GitHub](https://github.com/talialabs/talia/issues) with

- the text of **Copy diagnostics**, from **Details** in the app,
- what `talia connect status` says on the machine, without your e-mail address,
- the time at which it happened.

An issue can be read by everybody. The copied text has no sign-in, no code and no e-mail address in it, but the name of
the machine, and its address where the error names it, which can be your own one if you paired directly or with an
address of your own: change them if you do not want to show them.
