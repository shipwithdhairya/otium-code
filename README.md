<div align="center">
<img src="docs/images/logo.svg" width="96" alt="">

# Otium Code

**It works on your tickets. You get your time back.**

A Windows app that picks up your Jira tickets, works on them with your own Claude and Codex accounts, and opens the pull requests.

### [⬇ Download for Windows](https://github.com/shipwithdhairya/otium-code/releases/latest/download/Otium-Code-Setup.exe)

> **Only download Otium Code from this page.** Copies from anywhere else aren't from us and may not be safe.

Windows 10 or 11, 64-bit · [All versions](https://github.com/shipwithdhairya/otium-code/releases)

<img src="docs/images/planner.png" width="860" alt="The Planner, with two tickets being worked on at once and one waiting for review">
</div>

## What you can do with it

- **Hand over your Jira tickets.** The Planner picks them up by priority and works on one at a time, or on several when you choose. A ticket that is blocked by another in Jira waits for it.
- **Let tickets know about each other.** You see when two of them change the same file, and a ticket that waited for another starts with what was done there.
- **Let it work around the clock.** It carries on while you're away, for as long as your PC is on.
- **Keep going at a usage limit.** If you allow it, work moves to your next Claude or Codex account.
- **Stay in charge.** Turn on review, and nothing is pushed until you have seen the changes and pressed Approve and Push.
- **Decide on comments first.** New Jira and pull request comments wait for you. You choose which ones need work.
- **Install skills more safely.** Skill Guard scans every skill before it is installed, without running it.
- **Connect your tools.** Jira, Confluence, GitHub, Bitbucket, GitLab, and AWS, Google Cloud or Azure accounts.
- **Change several repositories for one ticket,** each with its own pull request, never touching your own checkouts.

| Threads Side by Side | Comments |
|---|---|
| ![Two agents working next to each other](docs/images/threads.png) | ![You decide which comments need work](docs/images/comments.png) |

| Results | Skill Guard |
|---|---|
| ![Every ticket on one board](docs/images/results.png) | ![Skills are scanned before they are installed](docs/images/skills.png) |

## Install

1. Have [Claude Code](https://code.claude.com/docs/en/setup) or the [Codex CLI](https://github.com/openai/codex), and [Git](https://git-scm.com/download/win) 2.40 or newer.
2. [Download the installer](https://github.com/shipwithdhairya/otium-code/releases/latest/download/Otium-Code-Setup.exe) and run it.
3. Follow *Set Up* in the app: sign in, connect Jira, add your repositories.

**Windows may show a warning** because the app is new and not signed yet. Click **More info**, then **Run anyway**.

Want to check your download first? Run `Get-FileHash Otium-Code-Setup.exe` in PowerShell, in the folder you downloaded it to.
The code should match the one on the [release page](https://github.com/shipwithdhairya/otium-code/releases/latest).

## Your data

There is no Otium Code server and no tracking. Everything stays on your PC, with tokens stored encrypted, and goes only to the
services you connect. Agents run commands on your PC as you: read the [safety notes](docs/GUIDE.md#safety-notes) before you
give them more freedom. A clean Skill Guard scan is no proof that a skill is safe.

## Build it yourself

Needs [Node.js](https://nodejs.org), [Rust](https://rustup.rs) (MSVC) and the Visual Studio C++ Build Tools.

```bash
npm install
npm run dev     # with live reload
npm run build   # makes the installer
```

## More

[Everything it does](docs/GUIDE.md) · [Contributing](CONTRIBUTING.md) · [Report a security problem](SECURITY.md) · [Using it within the providers' terms](docs/GUIDE.md#using-it-within-the-providers-terms)

## License

[Apache License 2.0](LICENSE). Not affiliated with Anthropic, OpenAI, Atlassian or the other services named here.
