# Phone companion: setting up Tailscale Serve

The phone companion doesn't exist yet. This guide covers the part that can be checked now: publishing a small test server, the probe, from a laptop to your own phone through [Tailscale Serve](https://tailscale.com/kb/1312/serve), and undoing it. [Pairing a phone with a laptop](device-pairing.md) has the design this is for.

**Not yet run on a real tailnet.** The commands come from Tailscale's documentation as read in December 2026, listed under [Sources](#sources). Where that documentation doesn't answer something, this guide says so. The [checklist](#real-tailnet-checklist) records what still has to be seen.

Names here are made up: the laptop is `studio` and the tailnet is `yak-bebop.ts.net`.

## Before you start

**Use Serve, never Funnel.** Serve is reachable from your tailnet. Funnel is reachable from the whole internet. The two commands look alike, so read each one before running it.

You need:

- Tailscale on the laptop and the phone, signed in to the same tailnet.
- The `tailscale` command on the laptop. On a Mac with the Standalone app, install it from **Settings > CLI integration**. With the App Store app, use `/Applications/Tailscale.app/Contents/MacOS/Tailscale` in place of `tailscale`.
- Node and a copy of this repository, for the probe.
- For the forged header check, a second computer on the tailnet.

## 1. Give the laptop a neutral name first

Do this before turning on HTTPS and before the first `tailscale serve`. If HTTPS is off, `serve` offers to set it up and turns it on as part of that.

HTTPS certificates are recorded in public Certificate Transparency logs. An entry holds the machine's full name, such as `studio.yak-bebop.ts.net`, and the logs are append-only: **a name can't be taken out later.** A computer often takes its name from its owner, so the default may publish yours.

Tailscale's page mentions this for devices where `tailscale cert` is run. It doesn't say whether the certificate Serve fetches is logged too. Assume it is.

1. Open the [Machines page](https://console.tailscale.com/admin/machines) of the admin console.
2. In the laptop's menu, choose **Edit machine name**.
3. Turn off **Auto-generate from OS hostname** and enter a name that says nothing about you, your employer or the device's purpose.
4. Check the tailnet's own name on the [DNS page](https://console.tailscale.com/admin/dns). It is part of the logged name.

`tailscale set --hostname=studio` also changes the name. What a rename does to an existing certificate or a running Serve isn't documented, which is another reason to do it first.

## 2. Record what is already published

```sh
tailscale serve status
tailscale serve status --json
tailscale funnel status
```

Keep the output, privately. If something is already listed, it belongs to something else: leave it alone, and never use `tailscale serve reset`, which clears all of it. If port 7443 is taken, use another port throughout, but not 443, 8443 or 10000. Those are the only ports Funnel can use, so staying off them means this port can't be opened to the internet by mistake.

## 3. Start the probe

```sh
node scripts/serve-probe.mjs
```

It listens on `127.0.0.1:47616`, holds no data and writes nothing to disk. It has a page, its script, the identity headers it received and a stream of one event a second for ten minutes. Everything else is refused.

By default it says only whether each header is `present` or `absent`, so its output can be pasted in public. `--show-login` adds the login; don't paste that. `--port` changes the port.

Open `http://127.0.0.1:47616` on the laptop first. The count should rise once a second.

## 4. Turn Serve on

In a second terminal:

```sh
tailscale serve --https=7443 http://127.0.0.1:47616
```

Write `127.0.0.1`, never `localhost`: Tailscale may try `localhost` over IPv6 (`::1`) first, where the probe doesn't listen and another account's program on the laptop could.

Without `--bg`, it runs only until you press Ctrl+C and doesn't come back after a restart. That is what a test needs.

If it shows a link asking to turn on HTTPS, stop unless step 1 is done.

**Read what it prints.** It should say `Available within your tailnet:`. If it says `Available on the internet:`, press Ctrl+C: that is Funnel.

## 5. Check what is exposed

In a third terminal, run the three commands from step 2 again. Compared with your record, there should be one new entry: port 7443, going to `http://127.0.0.1:47616`. `tailscale funnel status` should show nothing new.

Then turn Tailscale off on the phone and open `https://studio.yak-bebop.ts.net:7443`. It shouldn't load. Turn Tailscale back on.

Who can reach it:

- Every device your tailnet policy allows. Tailscale's example of the default policy allows every device to reach every other.
- Possibly people you have [shared the laptop](https://tailscale.com/kb/1084/sharing) with. The sharing page doesn't mention Serve, but Serve's page says that external users of a shared device get identity headers too.

This is why being on the tailnet will grant nothing in Flare Desk, and why the companion needs pairing. See also [limiting the port](#optional-limiting-the-port).

## 6. Run the checks

**Streaming.** On the phone, open `https://studio.yak-bebop.ts.net:7443`. Keep the page in front and the screen on for ten minutes, until the state is `finished`. Copy the whole Events block.

| Line       | Meaning                                                                        |
| ---------- | ------------------------------------------------------------------------------ |
| `received` | 600 when everything arrived                                                    |
| `together` | Events less than a quarter of a second after the one before, a sign of batches |
| `longest`  | The longest gap in milliseconds; about 1000 is normal                          |
| `verdict`  | `Arriving one by one`, or `Arriving in batches or with long gaps`              |
| `missing`  | Events that were skipped; should be 0                                          |
| `valid`    | `no` if the page went to the background, so run it again                       |

The page doesn't reconnect: a dropped connection is a result. If events arrive in batches, or the connection drops again on a second run, record that and choose the long poll in the [design](device-pairing.md).

**Identity headers.** The same page lists them. From a phone signed in as a person, the login should be `present`. Tailscale documents that these headers are missing for tagged devices.

**A forged header.** Tailscale documents that Serve removes identity headers sent by the client. From the second computer:

```sh
curl -H 'Tailscale-User-Login: forged@example.invalid' https://studio.yak-bebop.ts.net:7443/identity
```

`FORGED VALUE` must not appear. If it does, stop and report it. For comparison, send the same header past Serve, on the laptop:

```sh
curl -H 'Tailscale-User-Login: forged@example.invalid' http://127.0.0.1:47616/identity
```

Here `FORGED VALUE` does appear, and always will: any program on the laptop can do this. The login is a label, never proof of who is asking.

## 7. Turn it off

1. Press Ctrl+C in the `tailscale serve` terminal, then in the probe's.
2. Run the three commands from step 2 again. The output should match your record.
3. Open the address on the phone. It shouldn't load.

A mapping started with `--bg` stays on after the terminal closes and returns after a restart. Turn it off with the same options and `off`:

```sh
tailscale serve --https=7443 off
```

If Funnel was ever turned on for a port, use the same form, with that port:

```sh
tailscale funnel --https=443 off
```

### Undoing the rest

| Change             | How to undo it                                                                                                                                                                                          |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| HTTPS certificates | **Disable HTTPS** on the [DNS page](https://console.tailscale.com/admin/dns). This breaks HTTPS links to every machine on the tailnet and doesn't revoke certificates. Skip it if you used HTTPS before |
| Machine name       | Edit it again on the Machines page. Going back to a personal name while HTTPS is on can publish that name                                                                                               |
| Public log entries | Can't be undone                                                                                                                                                                                         |

## Optional: limiting the port

A tailnet policy can restrict port 7443 to your own devices. The [design](device-pairing.md) shows such a grant. It isn't repeated here as something to paste, because on its own it changes nothing: grants only add access, and the default policy already allows everything.

It takes effect only once the default allow-all rule is removed. That cuts off **everything else** on the tailnet that no other rule allows, such as remote logins, file shares and other people's access. Plan rules for all of that first, and keep a copy of the old policy. The companion doesn't depend on this, since pairing is what protects it.

## Real-tailnet checklist

Paste only masked output here, and never the real machine name, tailnet name or login.

| Record                                    | Value |
| ----------------------------------------- | ----- |
| Date                                      |       |
| Laptop system and Tailscale version       |       |
| Phone model, system and Tailscale version |       |
| Phone browser and version                 |       |
| Commit of the probe                       |       |

For [task 1](device-pairing.md#tasks):

- [ ] The laptop had a neutral name before HTTPS was turned on.
- [ ] `serve` printed `Available within your tailnet:`, and Funnel showed nothing new.
- [ ] Serve reaches 127.0.0.1, not ::1: `tailscale serve status` shows `http://127.0.0.1:47616`, and the phone's requests appear in the probe's terminal.
- [ ] The phone couldn't open the address with Tailscale off.
- [ ] Ten minutes on Wi-Fi: 600 received, 0 missing, `Arriving one by one`, `valid: yes`.
- [ ] Ten minutes on cellular, with the same result.
- [ ] If either failed twice, the long poll was chosen and the design updated.
- [ ] The login was `present` from the phone.
- [ ] The forged header didn't get through Serve.
- [ ] After turning it off, the status matched the record from step 2 and the address didn't load.

For later tasks, once there is an app to test:

- [ ] Secure Enclave keys, Face ID and the locked-phone rule.
- [ ] Scanning with the camera.
- [ ] Certificates, streaming and name lookup inside the iOS app, and moving between Wi-Fi and cellular.
- [ ] No local network prompt, on iOS and on macOS.
- [ ] A `POST` without a body arrives without one. If Serve sends it on as chunked, the gateway refuses it, and stopping a task from the phone fails.
- [ ] Laptop sleep and wake, phone suspension for several minutes, and revoking while the phone is offline.
- [ ] A second tailnet device without a key, and the tailnet policy.

### What the automated test can't show

`scripts/serve-probe.test.mjs` runs over loopback, without Tailscale. It shows what the probe does with the headers it is given and that it sends each event separately. It can't show whether Serve removes forged headers, which headers it adds, whether it holds events back, or anything about certificates, names or phones.

## Sources

- [Serve](https://tailscale.com/kb/1312/serve) and its [command](https://tailscale.com/kb/1242/tailscale-serve): output, identity headers, `--bg`, `off`, `status` and `reset`.
- [Funnel](https://tailscale.com/kb/1223/funnel) and its [command](https://tailscale.com/docs/reference/tailscale-cli/funnel): public exposure and its three ports.
- [HTTPS certificates](https://tailscale.com/docs/how-to/set-up-https-certificates): public logs, turning HTTPS on and off.
- [Machine names](https://tailscale.com/kb/1098/machine-names) and the [command line](https://tailscale.com/kb/1080/cli): renaming and installing the command.
- [Grants](https://tailscale.com/docs/reference/syntax/grants) and [examples](https://tailscale.com/docs/reference/examples/grants): the default policy.
- [Sharing](https://tailscale.com/kb/1084/sharing): people outside the tailnet.
