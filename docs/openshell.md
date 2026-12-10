# OpenShell sandboxes

Run agents inside [NVIDIA OpenShell](https://docs.nvidia.com/openshell/latest/) sandboxes.
Herdr opens each sandbox like any other machine: spaces, tabs, files and agent status work as usual,
and the sandbox's policy decides which folders and hosts everything started there can reach.

Open it from the command palette (OpenShell sandboxes) or from Add machine (An NVIDIA OpenShell sandbox).

## Before you start

- The `openshell` command and a running gateway: `openshell status` says Connected. Tested with OpenShell 0.1.8 on Linux with the Docker driver.
- An image with your agent installed. OpenShell's default image has no agents. OpenCode publishes `ghcr.io/anomalyco/opencode:latest`; for Claude Code and other agents, use or build an image that has them.
- Credentials as OpenShell providers (`openshell provider create …`), named in the role. Sandboxes get a placeholder, never the secret.
- Agent status comes from the agent's own reports, as everywhere in Herdr: Claude Code sends them; OpenCode needs a status plugin in its image.

## Make a sandbox

Pick a role, type a name (up to 19 lowercase letters, digits and dashes), press Create. Herdr writes the role's policy, creates the sandbox, waits until it is
ready, adds it as a machine with the same name (copying herdr-core into it), and opens a space in `/sandbox` running the role's agent. If the image lacks that agent, the space starts a shell and the + menu lists the agents it has.

Keep the dialog open until the space opens. If you close it sooner, OpenShell still makes the sandbox: open the dialog again, press Connect, then Open.

Each sandbox in the list offers:

| Action | What happens |
| --- | --- |
| Open | a new space on the sandbox with its role's agent |
| Connect | adds the sandbox as a machine again, e.g. after you removed the machine |
| Apply network rules | the role's current network rules, on the running sandbox |
| Stop, Start | stops and starts it; files stay, programs that ran there end, the machine reconnects |
| Delete | asks first, then closes its spaces and deletes the sandbox, the machine and the files Herdr kept for it |

## Roles

A role is what a sandbox is made from. Edit roles in the Roles tab; the policy OpenShell gets is shown below the form.
Herdr starts with OpenCode, Claude Code (choose its image) and Any agent.

| Field | Meaning |
| --- | --- |
| Agent | the agent to start, by its name in `programs.json` (`claude`, `opencode`, `codex`…); empty starts a shell |
| Image | the container image the sandbox starts from |
| Providers | OpenShell providers to attach: credentials, and the network rules their profiles add. After changing a credential, Stop and Start the sandbox |
| Environment | `KEY=value` lines; names that look like secrets are refused |
| More read-only and writable folders | added to the folders every sandbox gets |
| Landlock | required (refuse to start without it) or best effort |
| Network | hosts the sandbox may reach: host, port, access (`read-only`, `read-write`, `full`) and the programs allowed to use it; everything else is denied |

Every policy also allows reading the system folders, writing `/sandbox` and `/tmp`, and opening terminals (`/dev/pts`).
OpenShell applies folders and Landlock when it creates a sandbox, so changes to them apply to new sandboxes.
Network rules change on a running sandbox with Apply network rules.

## What Herdr keeps

- `~/.config/herdr-app/openshell/<sandbox>/`: the sandbox's `policy.yaml`, `ssh_config` (OpenShell's ssh entry) and `connect` (the script Herdr connects with).
- Roles, and the role each sandbox was made with, in Herdr's shared state.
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
