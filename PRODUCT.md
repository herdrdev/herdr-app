# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

A native desktop app (GPUI, a thin fork of Herdr) for macOS, Windows and Linux; the Megamind interface is JS mods (`megamind/mods/*`). Screens are prototyped in HTML (`megamind/prototypes/`) before they become mods. Not mobile.

## Users

- Today: Gabriel (Megamind's creator and owner), his partners and their companies: ARCA, Omni and Prolitq. Most partners use Windows.
- João, a friend who downloaded Megamind, runs it on his own infrastructure and is customizing it: the "fork it and make it yours" case.
- Once open source: teams in companies of any field, schools and universities, and people invited temporarily into a piece of multiplayer work.
- The situation: each person runs several AI agents across several projects at once and needs to know who (person or agent) is where, what changed and what needs them.

## Product Purpose

Megamind is the tool and the bridge for multiplayer development: agents with agents, humans with humans, and agents with humans, in the same project. It gives that work organization, context, RSI and transparency. It is for research, daily use and development.

Success: becoming the industry standard for multiplayer work between people and agents, anywhere that logic is needed.

## Positioning

- Open source: anyone can fork it, take Megamind for themselves, run it on their own infrastructure and customize it. Setup can be done by the person or by the Megamind company.
- It does not replace the AI tools people already use: it works with ChatGPT, Claude, Gemini and any CLI. The recommended one is always Agent.
- The GitHub organization mirrors the company: projects, servers, VMs and computers.

## Operating Context

- Work spaces per project, with terminals and agents that keep running (herdr-core), across several machines.
- The local `mm` client signs in and holds the credentials; mods use only mm's local API and never store tokens.
- Per-company hubs connect people, conversations, requests and shared spaces.

## Capabilities and Constraints

- Works on Windows (most partners), macOS and Linux.
- Megamind's customization lives in mods; the rest of the app follows Herdr upstream and is synced weekly. Outside mods, only the exceptions listed in FORK.md.
- Megamind's contract (hub, `mm`, MCP tools) holds for every client, including people who use only Claude Code or another CLI without this app.
- Open decision: how temporary participation works (invite, leave, cutting access).

## Brand Commitments

- The Megamind brand; Gabriel is its creator and owner. Open source.
- The Megamind company earns from donations, intellectual property, and implementation and maintenance for those who do not want to do the setup themselves (companies, schools, universities).
- Interface text in English.

## Evidence on Hand

- Real use today at ARCA, Omni and Prolitq, and João's fork. There are no testimonials, usage numbers or published cases: do not invent them.
- The official mark is Fila: three aligned profiles with neutral mouths. Masters and the Spectrum illustration collection live in `megamind/brand/`; `scripts/megamind-icons.py` generates the desktop and in-app icons.

## Product Principles

1. Multiplayer first: every screen answers who is here (person or agent), what they are doing and what needs me.
2. Transparency and context: what an agent or a person did stays visible to those who share the project.
3. Open and yours: forkable, runs on its users' infrastructure, customizable through mods.
4. A bridge, not a replacement: works with the AI tools people already use.
5. The core is a shared contract: what only this app does must not become a hidden Megamind rule.
