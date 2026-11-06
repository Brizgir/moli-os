# Security

## Reporting a vulnerability

Please do not open a public issue. Use GitHub's private vulnerability reporting (the
**Security** tab of the repository, **Report a vulnerability**). You will get an answer as soon
as possible; Moli is maintained on spare time, with no service-level promise.

## What Moli trusts, and what it does not

Moli runs a home: knowing its trust model helps you install it safely and find what matters.

- **The home network is trusted by default, the bedrooms are not.** In the default `trusted`
  dashboard mode, a device on the local network commands the house without a code, like a light
  switch on the wall: anywhere but in a protected room, on a machine (a computer, a print at
  work), or to take a device out of a protected room. There, the house code is needed, because
  any program on the network can claim to be the dashboard: only the code proves a person
  (typed once, a session lasts 30 days on that browser). The code is also needed to approve
  what commits the house: an automation, an order an agent asked for. Set `[guard] dashboard =
  "pin"` to require the code for every command: from the dashboard, an agent, a script or the
  command line alike, the order waits for a person (only automations a person approved still
  run on their own).
- **Agents never act freely.** Orders from agents (MCP), scripts (REST), the command line, and
  anything that only claims to be the dashboard go through the guard: in protected rooms (and,
  for agents and scripts, during quiet hours; in `pin` mode, everywhere and always) they wait
  for a person. An automation written by an agent stays a draft until a person approves its
  exact version.
- **Browsers**: a write sent from another site's page (by its `Origin` or `Sec-Fetch-Site`) is
  refused, and no page can show the dashboard inside a frame.
- **A demo house** (`[server] demo = true`) lets anyone play with it, from anywhere, and keeps
  nothing a visitor writes (names, plan, routines, people, code).
- **Guests** see and command their rooms only: no other room, no camera, no one's location, no
  journal, no assistant, no setting, and no phone of their own (notifications go to the
  household's people only). Switching the voice satellites' recording on, and hearing it, takes
  the code. Once their stay is over, or once a person is removed (or an e-mail taken off their
  card), Moli treats that e-mail as a stranger's even if the Cloudflare Access rule still lets
  it in. With `[server.access] known_only = true`, Moli lets in only the e-mails of its people.
  A guest is recognized only signed in (password) or through Cloudflare Access: on the home
  network without a session, a guest is the household like any device there. These limits
  therefore hold for guests who come from outside; at home, give them a separate guest Wi-Fi.
- **Pairing a phone** takes a person: the code, or someone Moli knows by Cloudflare Access or a
  password (never a guest), or this very machine. A paired phone receives the house's
  notifications from anywhere. The house is told of every phone paired, with who or which
  address paired it.
- **The assistant's model** (when a household sets one up, with its own key) is never given
  anyone's precise location or Wi-Fi name, and its key never travels over plain HTTP.
- **Never expose Moli to the Internet directly**, and never put a reverse proxy in front of it,
  on the same machine or on another of the home network (every request would look local or of
  the house; Moli treats any relayed request, `X-Forwarded-For`, `Forwarded` or `X-Real-IP`, as
  coming from outside). For remote access: a VPN subnet router, or Cloudflare Access, whose
  signed identity Moli verifies itself (`[server.access]`).
- **DNS rebinding**: only the names configured in `allowed_hosts`, `localhost` and addresses
  typed as such are accepted in `Host`.
- **Secrets** (device keys, tokens, the house code) live in an encrypted store
  (ChaCha20-Poly1305), keyed by a master key given by the environment or, on a new house,
  written to `data/master.key` (mode 0600, never in a backup). Nothing secret goes in
  `moli.toml`.
- **The installation code** of a new house is printed once in the logs, is good for one hour,
  and opens only a house that never had a code. Whoever reads the machine's logs can install
  it: finish the installation right after the first start.
- **Dependencies** are checked against the RustSec advisory database on every change and every
  week (`cargo deny`: advisories, licenses, sources). An advisory is ignored only when it
  cannot reach Moli, with the reason written in `deny.toml`. Dependabot proposes updates
  each week, for releases at least 7 days old; the workflows pin their actions by commit.

Out of scope: a compromised host machine, a malicious device on a network you declared trusted,
physical access to the data folder together with its master key.
