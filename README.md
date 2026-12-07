# Cappy Buddy

A tiny pixel capybara that floats on your desktop and shows what your AI agents are doing, including
when the tool itself has gone quiet.

![The capybara's moods: sleeping, working with a progress bubble, swimming through a background job, needing you, happy, worried and confused](docs/moods.png)

Long agent runs often give no feedback, and pop-ups sometimes never arrive. The capybara stays in
view and always shows a state, so you can tell at a glance whether to keep waiting or step in.

## You choose

Some people want a helper that touches nothing. Others want one that knows their sessions, their
limits and, later, their calendar. Cappy Buddy doesn't pick for you.

- **It starts small.** The base only watches which agents are running, from files already on your
  computer.
- **Everything beyond that is a choice.** Each extra says what it reads, where that goes and what
  you get for it. You can turn it on or off at any time.
- **Private and convenient are both fine.** An extra that signs in or connects to a service is
  allowed to exist. It is never switched on for you, and the capybara works without it.
- **It tells you the limits.** If something is rough, untested or can't be done, it says so.

### Your choices today

| Choice | Starts | What it reads | Where it goes | What you get |
|---|---|---|---|---|
| Agent status | On, it is the base | Claude Code's and Antigravity's session files | Stays in memory | Moods, badge, alerts |
| Session details | On, untick it in the menu | Your local transcripts and Antigravity's `task.md` | Stays on your computer | Percentage, time left, latest message |
| Claude plan limits | On, untick it in the menu | The Claude desktop app's own usage history file | Stays in memory | Your 5-hour and weekly usage in the panel |
| Claude plan limits from the terminal | Off | What Claude Code hands to a status line | A small file on your computer | The same, with reset times, for terminal sessions |
| Antigravity hooks | Off | Antigravity's hook events | A small file on your computer | Sharper Antigravity status |
| Reports from other tools | Off, until something calls `buddy` | Only what that tool sends | A small file on your computer | Any job or agent on the capybara |

**Today nothing in Cappy Buddy connects to the internet.** Choices that do, such as reading a
calendar after you sign in, are planned as separate parts you add yourself. See the roadmap.

## What it shows

| Mood | Meaning |
|---|---|
| Sleeping | Nothing is running |
| Walking, with sparks | An agent is working |
| Swimming | A background job is still running after the agent went quiet |
| Sitting and bouncing, with a red `!` | An agent needs your answer |
| Hopping, with hearts | Something just finished |
| Sweating, with a drooping sprout | A task failed |
| Sitting, with a `?` | A status it doesn't recognize, rather than a wrong guess |

**Speech bubble.** While work runs, a bubble shows a rough percentage with the rough time left under
it, up to the point the agent stops, whether it finished or needs you. With several sessions, it
follows the one you have waited on longest.

**Keep the mouse on it for 3 seconds** to see each active session's current step and latest message.
Move away and the panel disappears.

The badge counts what is active. The capybara also lives in the system tray, and sends a desktop
notification when something needs you, fails, or finishes after running for at least 2 minutes.

## Status

Early, version 0.1, for **Windows and macOS**. The Mac version is newer and less tested. Install it
by building from source.

## Works with

| Tool | How | Tested |
|---|---|---|
| Claude Code, including the desktop app | Automatic, nothing to install | Yes, on Windows |
| Google Antigravity | Automatic from transcripts + `task.md`, plus optional `buddy agy-hook` | Sessions on Windows. Hooks and subagents not yet |
| Any command or script | `buddy run` | Yes |
| Any other agent or tool | `buddy start` and `buddy report` | Commands tested, specific tools not yet |

Dedicated adapters for other agents are on the roadmap. Until then, `buddy` works with anything that
can run a command.

## How rough is rough?

Estimates are honest ranges, never a countdown, and they readjust as a run goes on.

- **Time left** comes from how long your own past turns took, given how long this one has been
  running. If a run outlasts your history, it just says how long it has been running.
- **Percentage** needs a task list from the agent. Without one, the bubble shows only the time. It
  never guesses a percentage from time alone, because in testing that was far off.

In a small test on one person's history, the task-list percentage was typically about 15 points from
how far through the run really was.

## Build

You need [Rust](https://rustup.rs).

```bash
cargo build --release
```

This produces `buddy-widget` and `buddy` in `target/release`. Run `buddy start` to meet the
capybara. Windows 11 may place its tray icon among the hidden icons, where you can pin it.

`buddy start` does nothing if the widget is already running, so a script or an agent can call it
freely. Windows can't replace a program while it runs, so quit the widget before rebuilding it, and
run `buddy start` again afterwards.

- **Move it:** drag it anywhere.
- **Hide, quit or change settings:** right-click it or its tray icon.
- **Show or hide quickly:** left-click the tray icon.

On a Mac the icon sits in the menu bar instead of a tray, and clicking it opens the menu. There is
no Dock icon. Alerts appear as notifications from Script Editor until the app ships as a signed
bundle.

To change the hover delay, set `hover_ms` in `~/.cappy-buddy-ai/settings.json`.

## Tell it about anything

Wrap a long job. Output and exit code stay the same:

```bash
buddy run --name "Nightly simulation" --eta 25m -- python simulate.py
```

Report from a script or hook:

```bash
buddy report "Data import" --status working --eta 10m --progress 40
buddy report "Data import" --status done
```

Statuses are `working`, `background`, `waiting`, `done` and `error`. Run `buddy status` to list
everything being tracked. It also tells you when the widget itself isn't running.

### From an agent without an adapter

Any agent that can run a command can use these three lines, from its hooks or its instructions file:

```bash
buddy start
buddy report "Refactor parser" --id my-agent-task --status working --progress 40
buddy report "Refactor parser" --id my-agent-task --status done
```

Give each agent its own `--id`, so two agents never overwrite each other's task. A report nobody
updates disappears after 6 hours, or after the time you pass in `--ttl`.

## Claude plan limits

The top of the hover panel shows how much of Claude's 5-hour and weekly limits you have used, and
how old those figures are. `buddy status` prints the same lines. To hide them, right-click the
capybara and untick **Show Claude limits**. There are two sources, and the newer one wins.

**The Claude desktop app.** It keeps a small history file of its own, `plan-usage-history.json`,
and Cappy Buddy reads the latest entry. Nothing to set up. The catch: the app adds to that file
often only for about a day after you open **Usage** in its settings, so the figures can be hours
old. When they are, the panel says so and suggests opening Usage. The file has no reset times, and
it is undocumented, so a Claude update may change it. Tested on Windows, November 2026.

**An estimate in between.** When the desktop app's reading is old, the weekly line adds where the
figure probably is now, for example `Weekly limit: 62% used, now about 70-80%, resets in 2 days`.
It compares your past readings with the tokens your local transcripts recorded between them, and
projects forward from the last reading. Treat it as rough:

- It is a range, rounded to fives. In one person's history the same amount of work moved the limit
  by quite different amounts, so the range can be wide.
- It only sees work on this computer. Claude on your phone, on the web or on another computer
  counts toward the limit too, so the real figure can be higher.
- It needs a few past readings to learn from, **Read session details** switched on, and a weekly
  reset time, which it takes from Claude Code's own cached figures. Without those it shows only the
  last reading.
- There is no estimate for the 5-hour limit.

**Claude Code in a terminal.** Claude Code hands the limits, with their reset times, to a status
line command. Add one to `~/.claude/settings.json`:

```json
"statusLine": { "type": "command", "command": "buddy claude-statusline" }
```

It prints nothing, so your status line stays empty, and the figures update after each reply. The
desktop app doesn't run status line commands, so this only helps terminal sessions. Tested with
sample data only.

Cappy Buddy doesn't read Claude's saved sign-in or your browser's cookies to fetch these figures,
as some tools do. Anthropic doesn't offer that to other apps.

## What each choice touches

Nothing here is sent anywhere. This is what the choices above read and keep on your computer.

**Session details.** To show progress it reads your local Claude Code and Antigravity transcripts,
which also contain your prompts, plus Antigravity's `task.md` checklists:

- **Task list and latest message:** read only for active sessions, held in memory, shown only in the
  hover panel, and never saved.
- **Timestamps:** used to learn how long turns take. Only those durations are saved, in
  `~/.cappy-buddy-ai/turn-history.json`.
- **Your prompts:** skipped over, never kept or shown. The exception is Antigravity, whose sessions
  are titled with the first line of your first prompt, shortened. That title appears in the panel
  and alerts, and is saved in the log below.

To turn it off, right-click the capybara and untick **Read session details**. It then stops opening
transcripts, and you lose the percentage, the time estimate and the message in the panel. Session
status keeps working, though for Antigravity it is rougher: it then relies on `buddy agy-hook` and
on when the transcript last changed.

**Claude plan limits.** From the desktop app's history file, two percentages and a time, read when
you open the panel and not saved. For the estimate, token counts, model names and times from your
local transcripts, and one reset time from `~/.claude.json`; none of it is saved. From a status line, two percentages and their reset times, saved
in `~/.cappy-buddy-ai/claude-limits.json`; remove the status line entry to stop.

**Its own log.** `~/.cappy-buddy-ai/activity.log` holds session names and states only.

## How it works

- **Light.** Native code with no browser engine. It waits for the operating system to report session
  changes, and checks progress every few seconds only while something is active. In a short test on
  one laptop it used under 1% of one CPU core and about 13 MB of memory while working.
- **Careful.** Claude Code's files are undocumented and may change, so anything it can't interpret
  shows up as unknown rather than a guess.

The `buddy-core` crate holds the tracking logic, adapters and sprites. Each operating system gets a
thin shell around it, and an adapter only has to translate a tool's signals into one shared list of
activities.

## Roadmap

- A first-run screen and a menu where you tick the parts you want, and download only those
- Calendar reminders, from a private calendar link or by signing in, as you prefer
- Finding and opening your documents by context
- Optional AI for summaries and advice: none, a model on your computer, or your own key
- A notice when you reach a Claude limit, with the time it resets
- Estimates declared by agents on long jobs, and a "possibly stuck" warning
- A Mac app bundle that starts at login
- Adapters for more agents
- More characters
- Simple phone notifications
- Start with Windows, and an installer

## License

[MIT](LICENSE). Cappy Buddy is an independent project and isn't affiliated with or endorsed by
Anthropic or any other AI company. Product names are used only to describe compatibility.
