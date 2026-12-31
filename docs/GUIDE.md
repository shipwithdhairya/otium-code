# Otium Code in detail

The app was first called AgentDeck. Its data folder (`~/.agentdeck`) and some internal names keep that name, so nothing has to be moved.

It runs only as a desktop app: the UI talks to the Rust backend over Tauri's in-process IPC, and there is no
HTTP server or open port, so a web browser can't reach it.

## What it does

- **Threads.** These are T3-style chat sessions with Claude Code or Codex in a working directory. Each turn runs on
  one account. If that account is rate limited, or its 5-hour or weekly usage is above your threshold, the turn
  moves to the next account automatically.
- **Multiple AI accounts.** Every Claude or Codex account gets its own config folder (`CLAUDE_CONFIG_DIR` /
  `CODEX_HOME`), so many logins coexist. You sign in with a subscription login (Otium Code opens a terminal
  with the CLI's own sign-in).
- **Jira & Confluence.** Browse issues (JQL), Confluence pages and your Confluence tasks across several Atlassian
  sites.
- **Confluence by project.** Pages are grouped by space and by the number their titles start with: "03 Track a parcel:
  Screens" is *Screens* under *03 Track a parcel*. Pages without a number are under *Other Pages*. Up to 1,000 are loaded.
- **Jira & Confluence tools for agents.** Every agent, in chat or the planner, gets Otium Code's own Jira/Confluence
  tools. It can search and read tickets and pages, comment, change status, create or edit issues, and create or
  update pages. Chat agents can use every connected Atlassian account; planner jobs get only their rule's account.
  Otium Code runs these tools itself, so tokens never reach the agent. Comments the agent writes carry the
  Otium Code marker, so the poller doesn't treat them as new work.
- **Chat controls.** Each chat has its own model (an exact version, or a family name to let Claude pick the version) and effort setting, a folder picker,
  and a `/` menu. Otium Code answers its own commands in the chat without running the agent: `/model` and `/effort`
  (each opens a list to pick from), `/mode`, `/usage` (live usage for the thread's account), `/status`, `/clear` and
  `/help`. Your Claude commands and skills appear in the same menu and are sent to the agent.
- **Search, filters and pages everywhere.** Every list has a search box, filters and pages: the Planner's Up Next
  and History, Jira results (key or text search, state, priority, type, project), Confluence (search),
  Confluence tasks, comments and attachments on a ticket, each Connections list, the activity log and the thread list.
  Jira and History are paged by the server, so large result sets stay fast.
- **Clearing history.** *Clear History* in the Planner removes finished jobs (or only those matching the current search
  and filters). Their threads stay, and the tickets aren't picked up again. *Clear Log* empties the activity log, which keeps its newest 2000 lines across restarts.
- **Jira tickets in full.** A ticket shows its details (dates, parent, labels, components, fix versions), description with
  its pictures, attachments (image previews; documents, pictures and similar files open in their usual app, and every
  other type is only shown in its folder), subtasks, linked issues and comments.
- **Interrupt by typing.** Sending a message while the agent is working stops the current turn and sends yours next,
  in the same conversation. On a planner job this also stops the job (Retry runs it again).
- **Usage.** Each account shows the 5-hour and weekly usage the CLI reported on its last run, and a window counts as 0%
  once its reset time passes. (Builds made for your own use with `--features personal` also ask Claude for live usage
  every 3 minutes and accept `claude setup-token` tokens. Both read a Claude sign-in token, which Anthropic doesn't allow
  in a product given to others, so normal builds leave them out.)
- **Permission modes.**
  - *Edit files* lets the agent edit files but not run commands.
  - *Auto* is Claude's auto mode: it runs commands, and Claude's safety checks plus your `settings.json` rules decide what's
    blocked. Your device-level `~/.claude/settings.json` applies to every account.
  - *Full access* turns the checks off.

  With Claude, recursive deletes, force-pushes and hard resets are blocked in every mode by a check that runs before each
  command (`src-tauri/src/guard.rs`). See Safety notes for what it doesn't cover.
- **Code graph by default.** Agents are pointed at the workspace's graphify graph, such as `D:\code\shop\graphify-out`, so they
  navigate code without reading files wholesale. Otium Code refreshes that graph daily in the background, code-only, with
  worktrees excluded by `.graphifyignore`.
- **Automatic resume.** A chat stopped by a usage limit continues when the limit resets. A chat cut off because Otium Code
  closed continues on the next start. Planner jobs wait for an account and restart after a crash. Press Stop or send a
  message to cancel a pending resume.
- **Quick follow-ups.** Claude Code stays open for 10 minutes after a reply, so your next message in that thread doesn't wait
  for its plugins and connectors to load again. At most two stay open (about 500 MB each), and none when memory is short.
  A new one starts, in the same conversation, after Stop, an error, or a change to its settings, model, plugins or accounts.
  One that waits is ended if it starts on anything by itself, and none waits with an Azure secret.
- **Sleep.** Windows isn't allowed to go to sleep by itself while an agent works. If you put the PC to sleep or close the
  lid, work continues after it wakes and is back online: an agent that is still alive carries on, and one that lost its
  connection or stays silent is started again in the same conversation. Time asleep doesn't count towards time limits.
- **Work happens beside your checkouts.** Planner jobs create a `wt-<ticket>-<repo>` worktree next to your own clone and
  never touch its branch or uncommitted files.
- **Projects.** Each project has its own screen with its own graph: `Atlassian account → Project → AI accounts
  (primary, fallback 1, fallback 2…)` and `Project → Directory (repo) → Git account + Cloud accounts`. Everything is set
  from that screen's panel: the project directory (pick a folder with a git checkout and Otium Code reads its remote
  and default branch), base branch, git and cloud accounts, the Atlassian source and what to watch, extra JQL (for
  example `project = PAY`), the AI account order, auto-start, permissions and instructions.
- **Several repos per project.** Add every repo a project spans (Projects → Repositories). A ticket starts in the
  default repo, or in the one whose **Jira Match** (components, labels or words in the summary) fits. When the agent finds
  the work needs another repo, it calls `add_project_repo` and gets a worktree on the same branch. Worktrees for a ticket
  sit together in `wt-<ticket>\<repo>` beside your checkouts, and every repo that changed gets its own pull request.
  Every turn of a ticket's thread lists the project's repos and asks the agent to do the whole ticket in all of them,
  including parts the ticket describes for another team or person, unless you say otherwise in the thread.
- **Nothing says "Otium Code" outside your machine.** Ticket branches are named `feature/<KEY>-<title>`; PR descriptions,
  Jira and Confluence comments carry no tag, and the agent is told never to mention it. Otium Code remembers the IDs of
  the comments it posts, so they are never taken for new work.
- **Branch each ticket starts from.** In the Planner, a waiting ticket has a **From** picker: the branch its new branch
  is created from (default: the repo's base branch).
- **Merge conflicts, after approval.** Conflicts are resolved only once a PR is approved, so reviewers see the change
  itself. Then Otium Code merges the latest base into the branch before pushing, and if that conflicts, the agent gets a
  turn to resolve it (comparing branches with `git diff HEAD...MERGE_HEAD`, `git fetch origin <branch>`, `git show`).
  Conflicts left unresolved undo the merge and nothing is pushed. You can also press **Resolve Conflicts** (Pull
  Requests or Planner; pick any branch to merge in), or tell the ticket's thread "this PR has merge conflicts": the
  agent uses `update_branch` and `push_ticket`.
- **Pull Requests.** Every PR Otium Code opened, pending merges first, with approval, comment counts and the comments
  themselves. New comments show as a red count on the PR and in the sidebar, with a notification. Everyone else's open
  PRs in the projects' repos are listed too. A PR opened outside Otium Code on a ticket's branch (the same branch, or one
  named after the ticket, like `bugfix/SHOP-94-…`) is linked to that ticket, so it gets Resolve Conflicts; comments
  made before it was linked don't become jobs. Once a ticket's PR is merged or declined, new work on the ticket opens
  a new PR from the same branch instead of pushing to the closed one. In a ticket's thread the agent can read and edit
  its PRs itself (`list_pull_requests`, `get_pull_request`, `update_pull_request`).
- **Review before pushing.** The **Changes** button on a job or pull request shows what a ticket changes in every repo.
  Comment on a line and send the comments to the agent. With *Let Me Review Changes Before They Are Pushed* on in the
  project, nothing is pushed until you press **Approve and Push**, and exactly the files you were shown are pushed.
- **Is it right?** The same page shows each requirement with the file that meets it (as the agent reports it), the tests,
  type checks and builds that really ran with their output, and screenshots. With **Second Opinion** on, another AI reads
  the changes first. It can only read files; what must be fixed goes back to the agent once.
- **Failed builds.** Builds of the PRs it opened are followed (Bitbucket, GitHub, GitLab). A failed one starts a job with
  its log, at most twice in a row. You're told when a PR is ready to merge: approved, nothing unread, builds passed. For
  Bitbucket the token needs `read:pipeline:bitbucket` to read logs; without it the agent gets only the build's name and link.
- **Results.** Every ticket on one board: Needs You, Working, PR Open and Finished, with a button for what it waits for.
  Opening a ticket shows its pull requests (number, repository and time, from Bitbucket, GitHub or GitLab), the time to
  merge, rework, failures and usage. Once a day a notice sums it up (Settings: *Morning Summary*).
- **Audit trail.** Pushes, pull requests, Jira and Confluence changes, approvals, account and setting changes and blocked
  commands, with CSV export. It is a plain table in the database: useful for looking back, not tamper-proof.
- **Skill Guard.** The **Skills** page is where skills and Claude plugins are installed: enter a GitHub address, a Git
  address or a folder. It is downloaded without running anything, scanned, and only the scanned copy is installed for the
  accounts you choose. *Blocked* (known malware, or something that can't be checked) can't be installed; *Warning*
  (something unusual) and *Runs Code* (hooks, tool servers and the like, common in plugins) need your approval; *No Warnings* is not a promise that it is safe. Plugins are loaded in the app's own runs with
  their files checked each time, and never update themselves. Skills already in your accounts and repositories are
  scanned before each run if they changed, and once a day in full; a blocked one stops the run until you set it aside or
  allow that exact version. Only files that changed are read again before a run. Skill Guard can be turned off in Settings:
  skills and plugins are then used without a check, and only a scan you start yourself still runs. A skill that Claude Code or Codex is using can't be set aside until you close it.
  Agents can't install skills themselves (`npx skills add`, `claude plugin install`,
  cloning into a skills folder). More lists of known malware can be put in the data folder's `threats` folder, in the
  format of `src-tauri/threats/leaderboardcoup.json`.
  The scan also marks instructions that would turn an agent against you (ignore other instructions, hide something from
  you, pass on secrets, go around permissions, hidden comments) with a *Warning*. It knows common English wording only.
- **AI Review.** Press it on a scanned or present skill, and a Claude or Codex account you choose reads the text and code,
  and quotes what looks wrong. It runs only when you press it, sends the skill's text to that provider and uses some of
  your plan. The reviewer can't open files, run commands or go online. Concerns need your approval before installing; an
  answer that can't be read is an error, not an all-clear; and it can never unblock a skill. It can be mistaken.
  Each skill shows one result: the worse of the scan and the review.
- **Backups.** A copy of the database every day (7 kept) and before each new version. Restore one in Settings.
- **Report a problem.** Settings → Backups → More writes a text file for a bug report without names, links, paths or tokens. You read it first.
- **Fits your team.** Per project: the Jira status after a push, the branch name pattern, and whether agents may change
  Jira and Confluence at all.
- **Markdown.** Messages, thinking, PR comments and notifications show markdown as formatting, and leftover markers in
  Jira and Confluence text are formatted too. What the agent writes to Jira and Confluence is converted to their own
  formatting (`src-tauri/src/md.rs`), falling back to plain text if Jira refuses it.
- **Repos that check before a push.** A repo can run its own tests before every push (a pre-push hook). Otium Code allows
  45 minutes for that and shows which check is running on the job and in the thread. A ticket's pushes go one at a time,
  a branch the remote already has isn't pushed again, and running out of time stops the checks too. Sending a message
  meanwhile doesn't interrupt the push; **Stop** on the job does.
- **In Review.** When a ticket's code is pushed (or its PR opened) in every repo that changed and the agent reports no
  pending decision, the Jira ticket moves to In Review. With a decision pending it stays put, and moves once that is
  settled. Tickets that are Done are never moved (`src-tauri/src/review.rs`).
- **Jira mentions.** The agent tags people as `@[Their Name]` (or `[~accountid:…]`); Otium Code turns that into a real
  Jira mention, which notifies them. `jira_find_user` looks people up.
- **Codex like Claude.** Codex's own list of models for your account, its live usage and its skills (as `/` commands) are read
  from Codex itself. A thread and a project have one model for Claude and one for Codex, so a fallback account always gets a
  model it knows. *Edit Files* and *Auto* use Codex's Windows sandbox: it can write in the work folders and has no
  network, so it can't install packages. *Let Codex Use the Network in Auto Mode* (Settings, off) allows that in Auto; it can
  read files anywhere on the PC, so with a network a harmful ticket could make it send them out. Codex also reads a repo's `CLAUDE.md` when there is no `AGENTS.md`. Its terminal-only commands (`/compact`)
  don't exist here, and it reports no cost, so Results counts only Claude's.
  The connectors of the ChatGPT account (Jira, automations) are switched off, so Jira is only written through Otium Code.
- **Default model per project.** A project's Default Model and Effort apply to its new threads. Change them
  mid-conversation in the thread (Model and Effort chips, or `/model` and `/effort`); the thread keeps that choice.
- **Threads side by side.** Drag a thread from the list to the right (or Ctrl+click it) to open it beside the others, up to
  four. A click in the list opens a thread in the pane you are using; *Show Only This* goes back to one.
- **Planner.** New work is placed by its Jira priority (Highest first; comments and PR reviews inherit their ticket's
  priority), and moves when the priority changes in Jira. *At Once* on the Planner says how many tickets start by
  themselves at the same time (1 to 5; one until you change it), also within one project; each has its own folders, branch
  and thread, and one ticket never has two agents. To work on one more right now, drag it from *Up Next* onto *Now Running*
  or press *Start Now*, up to five in all, even while the Planner is paused.
  That counts once: if the ticket has to go back to the queue, it waits like the others. More at once needs more memory and reaches the
  usage limit sooner. A ticket that Jira says *is blocked by* another waits until that one is finished: its pull requests
  are merged or, if it has none, it is done in Jira. The row says which ticket it waits for; *Start Anyway* doesn't wait,
  and neither does a ticket whose *From* branch is the other ticket's. Drag to reorder, or use
  *Sort by Jira Priority* to undo manual moves. A job that can't start because every AI account of its project is at
  its usage limit says so on its row, with the account, its usage and when it resets.
  Pollers fill it with new Jira tickets and Confluence tasks assigned to you, and with the comments you choose to
  start work on.

  For each job Otium Code creates an isolated git worktree and branch, then runs the agent through the rule's
  account chain. It then commits, pushes with the repo's git account, opens or updates the PR, and comments the
  link on the Jira ticket. Follow-ups reuse the same branch, PR and conversation.
- **Tickets that know about each other.** Only within one project, and always as information, never as instructions.
  - *Same files:* when two running tickets change the same file, the Planner and both threads say so, and both agents are
    told without being interrupted: Claude with its next command, Codex when it next uses one of the app's tools or starts
    a turn. The files are compared on your PC every half minute.
  - *Handover:* a ticket that waited for another one, or starts from its branch, begins with what is known about it: state,
    pull requests, changed files and its agent's summary. The thread shows exactly what was handed over.
  - *Look-up:* an agent can search the saved conversation of another ticket (`look_up_ticket`) when it needs a detail. It
    gets about a page, and the other agent isn't started or disturbed.
- **Comments.** New comments on tickets Otium Code already worked on, and on the PRs it opened, wait on the Comments
  page. They come one at a time, with the lines of code they are about. **Start Work** sends one to the Planner,
  **No Action** puts it aside, and **Go Back** takes the last decision back (work that has started stays). Nothing
  starts before you decide, also in projects with auto-start. Comments you approve on the same ticket, from
  Jira and from its PRs, share one card in the Planner and go to the agent together: the work waits up to two minutes for your
  decision on that ticket's other comments.
- **Cloud accounts.** Link a repo to the AWS / GCP / Azure accounts it's deployed to. Agents working on that repo get
  exactly those accounts:
  - AWS: as named profiles in a private config, copied from your `~/.aws` (SSO works) or built from access keys.
  - GCP / Azure: via environment variables.

  Accounts are marked read-only unless you allow writes. That is an instruction to the agent, not an IAM boundary,
  so give production accounts read-only credentials.

- **Keyboard.** `Ctrl K` opens the command menu: jump to any thread or planner job, start a new thread, check Jira
  now, or pause the planner. `Ctrl N` starts a new thread, and `Ctrl 1`–`Ctrl 9` switch between the pages.
  Every row and control works with Tab and Enter, `Alt ↑/↓` moves a waiting job, and `?` lists all shortcuts.

- **Themes.** Settings → Appearance has 14 themes: two light (Daylight, the default, and Paper Sand) and twelve dark,
  plus *Match Windows*, which uses Daylight or Graphite Night to follow Windows. A theme applies at once, the title
  bar follows it, and it is kept with your settings. The palettes live in `scripts/gen_themes.py`; run
  `python scripts/gen_themes.py web/src` after changing one.

## Requirements

- Windows 10/11 with WebView2 (preinstalled on current Windows).
- `claude` (Claude Code) and/or `codex` on PATH. Other paths can be set in Settings.
- `git` on PATH (2.40 or newer for repos with checks before a push). `aws` CLI only if you use AWS accounts.

## Build & run

```bash
npm install
npm run dev     # development: Vite + Tauri window with hot reload
npm run build   # installer: src-tauri/target/release/bundle/nsis/Otium Code_<version>_x64-setup.exe
```

Building needs Rust (MSVC toolchain) and the Visual Studio C++ Build Tools.

## Data

Everything is stored in `%USERPROFILE%\.agentdeck` (override with `AGENTDECK_HOME`):

- `agentdeck.db`: SQLite database.
- `secret.key`: AES-GCM key for stored tokens, itself encrypted by Windows for your Windows account, so a copied folder is
  useless elsewhere. It doesn't protect against programs running as you. Versions before 0.5.0 can't read it.
- `backups\`: database backups. `evidence\`: screenshots of tickets' work.
- `accounts\`: per-account CLI config homes.
- `worktrees\`: one git worktree per ticket.
- `cloud\`: private per-run AWS config.

## Safety notes

- New projects start with a **baseline**: work that already exists when you connect a project is recorded, not queued.
  Only new tickets start jobs by themselves. New comments always wait for your decision.
- Projects default to **auto-start**. Turn it off per project to require approval in the Planner.
- **Edit files only** permission blocks agents from running arbitrary commands. **Full access** lets them run
  tests and tools unattended.
- Ticket and comment text is passed to the agent as data, with instructions not to treat it as commands. Anyone who
  can write to your tickets can still influence what the agent does. Restrict projects with JQL, and prefer approval
  mode for projects with many external reporters. Comments always wait for your decision, and on a public GitHub repo
  those by people outside the team are marked.
- The command check is a guard rail against mistakes, **not a sandbox**: an agent that can run commands runs them as you.
  It covers Claude and Codex. Codex takes it as a hook that is trusted by its exact fingerprint and for that run only; your
  other hooks still need your own approval in Codex. If this Codex version can't run it, Full Access doesn't start.
- Codex also has its own sandbox: it writes only in the ticket's folders and has no network. Full Access turns it off (except
  in projects where you review changes first: there it stays on, and git is set to push nowhere). Some test runners that
  start other programs, like `node --test`, fail in it on Windows.
- Skill Guard finds known malware and common tricks, not every new attack. Skills installed from your own terminal are found at the next run or check,
  after your terminal may have used them.
- Claude can't open private SSH keys, AWS credentials, or Otium Code's own key and database with its file tools, and commands
  that name them are blocked. A program the agent writes could still read them.
- *Hide Secrets in Environment Variables* (Settings; on for new installs) removes variables named like a token, password or key.
- A repo's pre-push checks run without your git account's token. Git LFS uploads therefore use your own git sign-in.

## Tests

```bash
npm run typecheck
cd src-tauri && cargo test --lib tests::   # quick, needs nothing else
```

The `e2e_*` tests in `src-tauri/src/e2e_tests.rs` run real `git` and stand-ins for the agents, Jira and Bitbucket; each needs its own
`AGENTDECK_HOME` and `E2E_DIR` folder. `e2e_codex_*` and `e2e_live_usage` use a real account and a little of its usage.

## Using it within the providers' terms

This isn't legal advice, and the terms can change. Read those of Anthropic and OpenAI yourself.

- Otium Code starts the official, unmodified Claude Code and Codex programs. You sign in through them, with your own account
  or with an API key. Normal builds don't read or keep Claude sign-in tokens.
- **Several accounts.** Plan limits are made for ordinary, individual use, OpenAI's terms forbid getting around rate limits,
  and neither provider says clearly whether moving between your own subscriptions is allowed. So a new project has one
  account, and threads don't change accounts, until you decide otherwise. Installations from before 0.9.0 keep their settings.
- **Unattended work.** The providers recommend API keys for automation. New projects wait for your approval before a ticket
  starts; *Start Automatically* is a choice per project.
