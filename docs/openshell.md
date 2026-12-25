# OpenShell sandboxes

Run agents inside [NVIDIA OpenShell](https://docs.nvidia.com/openshell/latest/) sandboxes.
Herdr opens each sandbox like any other machine: spaces, tabs, files and agent status work as usual,
and the sandbox's policy decides which folders and hosts everything started there can reach.

The dialog has three tabs:

- **Sandboxes**: which role and network rule each sandbox has, and what you can do with it.
- **Roles**: what the agent can use inside a sandbox: image, agent, providers, environment, folders, Landlock.
- **Network rules**: which hosts a sandbox can reach, as named network rules any sandbox can use.

Open it from the command palette (OpenShell) or from Add machine (An NVIDIA OpenShell sandbox).

## Before you start

- The `openshell` command and a running gateway: `openshell status` says Connected. Tested with OpenShell 0.1.8 on Linux with the Docker driver.
- An image with your agent installed. OpenShell's default image has no agents. OpenCode publishes `ghcr.io/anomalyco/opencode:latest`; for Claude Code and other agents, use or build an image that has them.
- Credentials as OpenShell providers (`openshell provider create …`), named in the role. Sandboxes get a placeholder, never the secret.
- Agent status comes from the agent's own reports, as everywhere in Herdr: Claude Code sends them; OpenCode needs a status plugin in its image.

## Make a sandbox

Pick a role, type a name (up to 19 lowercase letters, digits and dashes), pick a network rule, press Create.
The list starts at "No network access": a sandbox reaches no host until you pick a rule. Herdr writes the policy
(the role's folders and Landlock, the rule's hosts), creates the sandbox, waits until it is
ready, adds it as a machine with the same name (copying herdr-core into it), and opens a space in `/sandbox` running the role's agent. If the image lacks that agent, the space starts a shell and the + menu lists the agents it has.

Keep the dialog open until the space opens. If you close it sooner, OpenShell still makes the sandbox: open the dialog again, press Connect, then Open.

Each sandbox in the list offers:

| Action | What happens |
| --- | --- |
| Open | a new space on the sandbox with its role's agent |
| Connect | adds the sandbox as a machine again, e.g. after you removed the machine |
| Apply network rules | lists the network rules with the sandbox's own marked; apply another to the running sandbox (see below) |
| Stop, Start | stops and starts it; files stay, programs that ran there end, the machine reconnects |
| Delete | asks first, then closes its spaces and deletes the sandbox, the machine and the files Herdr kept for it |

## Roles

A role is what a sandbox is made from: the agent and what it can use inside. Edit roles in the Roles tab; what the role
puts in the policy is shown below the form. Herdr starts with OpenCode, Claude Code and Codex (choose their images) and Any agent.

| Field | Meaning |
| --- | --- |
| Agent | the agent to start, by its name in `programs.json` (`claude`, `opencode`, `codex`…); empty starts a shell |
| Image | the container image the sandbox starts from |
| Providers | OpenShell providers to attach: credentials, and the network rules their profiles add. After changing a credential, Stop and Start the sandbox |
| Environment | `KEY=value` lines; names that look like secrets are refused |
| More read-only and writable folders | added to the folders every sandbox gets |
| Landlock | required (refuse to start without it) or best effort |

Every policy also allows reading the system folders, writing `/sandbox` and `/tmp`, and opening terminals (`/dev/pts`).
OpenShell applies folders and Landlock when it creates a sandbox, so changes to them apply to new sandboxes.

## Network rules

A network rule is a named list of hosts a sandbox may reach; everything else is denied. Make, edit and delete rules in
the Network rules tab; any number of sandboxes can use the same rule. Each host in a rule has:

| Field | Meaning |
| --- | --- |
| Rule | a name for this host in the policy: lowercase letters, digits, `-` and `_` |
| Host | a host name or IPv4 address; `*.example.com` covers its subdomains. Malformed names that OpenShell would load anyway (`-x.example.com`, `1.2.3`) are refused |
| Port | 1-65535 |
| Access | `read-only` (GET, HEAD, OPTIONS), `read-write` (also POST, PUT, PATCH) or `full` |
| Programs allowed | the real path of each program that may connect (not a symlink: `readlink -f` shows it); what it starts may connect too |

"No network access" is always in the list. The tab shows which sandboxes use a rule and the `network_policies` OpenShell gets.
Saving a rule changes no sandbox: apply it to each one. A sandbox whose rule was edited since says so, as does one whose
rule was deleted (it keeps the hosts it has) or whose policy was changed outside Herdr.

### Changing a running sandbox's network

Apply network rules on a running sandbox lists the network rules with its current one marked. Pick one and press Apply. Herdr:

1. reads the sandbox's policy from OpenShell (`openshell policy get <sandbox> --base`), not from its own files;
2. replaces only `network_policies` in it: folders, Landlock, process settings and any other section stay exactly as
   OpenShell has them, and the rules providers add are not part of it, so they stay too;
3. loads it with `openshell policy set <sandbox> --policy … --wait` (the file is `openshell/<sandbox>/network-policy.yaml`);
4. checks the result: the revision OpenShell made of it (the version and hash `policy set` prints) is loaded and is the one
   the sandbox runs, its `network_policies` are the rule's hosts, nothing else changed, and it is the same sandbox. The row
   says which policy version is loaded, or why OpenShell refused it.

The sandbox keeps running: it is never recreated, restarted or reconnected, and programs in it keep going.
If OpenShell refuses the policy, the sandbox keeps its previous rules and the row shows OpenShell's reason.
If it hasn't loaded within 60 s, the row says so and Herdr keeps checking that revision: a slow one can still load. If a
newer policy replaces it first (someone ran `openshell policy set` meanwhile), the row says so and the sandbox keeps its
previous network rule.
A gateway-wide policy (`openshell policy set --global`) blocks changes to single sandboxes; the row shows OpenShell's error.

Roles used to carry their own network rules: those became network rules named after their role, and sandboxes kept the hosts they had.

## What Herdr keeps

- `~/.config/herdr-app/openshell/<sandbox>/`: the sandbox's `policy.yaml`, `ssh_config` (OpenShell's ssh entry) and `connect` (the script Herdr connects with).
- `~/.config/herdr-app/openshell/<sandbox>/network-policy.yaml`: the policy Herdr last sent to change its network.
- Roles, network rules, the role each sandbox was made with and the network rule it has, in Herdr's shared state.
- Every sandbox Herdr makes has the label `herdr-app=true`: `openshell sandbox list --selector herdr-app=true` lists them.

## The environment programs get

OpenShell gives its ssh sessions the role's environment, the providers' placeholders and the certificate of the proxy
it checks HTTPS through (`NODE_EXTRA_CA_CERTS`, `SSL_CERT_FILE`…). herdr-core starts programs with its own environment,
and drops those when it starts by itself. So each connection first makes sure the sandbox's core has the session's
environment: it runs `hc server start`, and `hc server restart --fresh` if the core lost it, which keeps running programs.
Nothing is written to the sandbox's login files.

- If the sandbox's core crashes while Herdr is closed, what it starts before Herdr connects again lacks these variables.
- Programs keep the environment they started with. Stop and Start gives every program the current credentials.

## Security

The policy applies to everything Herdr starts in the sandbox. Herdr on your computer can do anything in the
sandbox, as with any machine. The sandbox reaches back only to terminals on your computer that started work in it:
spaces opened here started none. If an agent on your computer delegates into the sandbox with `hc run --on`,
the sandboxed agent can send text to that agent's terminal.

[Back to Herdr](../README.md)
