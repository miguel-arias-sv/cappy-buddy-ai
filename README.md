# Cappy Buddy

A tiny pixel capybara that floats on your desktop and shows what your AI agents are doing, including
when the tool itself has gone quiet.

![The capybara's moods: sleeping, working with a progress bubble, swimming through a background job, needing you, happy, worried and confused](docs/moods.png)

Long agent runs often give no feedback, and pop-ups sometimes never arrive. The capybara stays in
view and always shows a state, so you can tell at a glance whether to keep waiting or step in.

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

**Keep the mouse on it for 5 seconds** to see each active session's current step and latest message.
Move away and the panel disappears.

The badge counts what is active. The capybara also lives in the system tray, and sends a desktop
notification when something needs you, fails, or finishes after running for at least 2 minutes.

## Status

Early, version 0.1, **Windows only so far**. macOS is next. Install it by building from source.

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

## Privacy

It makes no network connections, and everything stays on your computer.

To show progress it reads your local Claude Code and Antigravity transcripts, which also contain
your prompts, plus Antigravity's `task.md` checklists:

- **Task list and latest message:** read only for active sessions, held in memory, shown only in the
  hover panel, and never saved or sent.
- **Timestamps:** used to learn how long turns take. Only those durations are saved, in
  `~/.cappy-buddy-ai/turn-history.json`.
- **Your prompts:** skipped over, never kept or shown. The exception is Antigravity, whose sessions
  are titled with the first line of your first prompt, shortened. That title appears in the panel
  and alerts, and is saved in the log below.

Its own log, `~/.cappy-buddy-ai/activity.log`, holds session names and states only.

To turn this off, right-click the capybara and untick **Read session details**. It then stops opening
transcripts, and you lose the percentage, the time estimate and the message in the panel. Session
status keeps working, though for Antigravity it is rougher: it then relies on `buddy agy-hook` and
on when the transcript last changed.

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

- Estimates declared by agents on long jobs
- A "possibly stuck" warning
- macOS menu bar version
- Adapters for more agents
- More characters
- Simple phone notifications
- Start with Windows, and an installer

## License

[MIT](LICENSE). Cappy Buddy is an independent project and isn't affiliated with or endorsed by
Anthropic or any other AI company. Product names are used only to describe compatibility.
