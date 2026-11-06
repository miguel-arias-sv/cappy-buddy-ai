# AI service buddy

A tiny pixel capybara that floats on your desktop and shows what your AI agents are doing, including
when the tool itself has gone quiet.

![The capybara's moods: sleeping, working, quiet background work, needs you, happy, worried and confused](docs/moods.png)

Long agent runs often give no feedback, and pop-ups sometimes never arrive. The capybara stays in
view and always shows a state, so you can tell at a glance whether to keep waiting or step in.

| Mood | Meaning |
|---|---|
| Sleeping | Nothing is running |
| Walking, with sparks | An agent is working |
| Walking slowly, with dots | A background job is still running after the agent went quiet |
| Hopping, with a red `!` | An agent needs your answer |
| Hopping, with hearts | Something just finished |
| Sweating, with a drooping sprout | A task failed |
| Looking puzzled, with a `?` | A status it doesn't recognize, rather than a wrong guess |

The badge counts what is active. It also lives in the system tray, and sends a desktop notification
when something needs you, fails, or finishes after running for at least 2 minutes.

## Status

Early, version 0.1, **Windows only so far**. macOS is next. Install it by building from source.

## Works with

| Tool | How | Tested |
|---|---|---|
| Claude Code, including the desktop app | Automatic, nothing to install | Yes, on Windows |
| Any command or script | `buddy run` | Yes |
| Any agent or tool with hooks | `buddy report` | Command tested, specific tools not yet |

Dedicated adapters for other agents are on the roadmap. Until then, `buddy` works with anything that
can run a command.

## Build

You need [Rust](https://rustup.rs).

```bash
cargo build --release
```

This produces `buddy-widget` and `buddy` in `target/release`. Start `buddy-widget` to meet the
capybara. Windows 11 may place its tray icon among the hidden icons, where you can pin it.

- **Move it:** drag it anywhere.
- **Hide or quit:** right-click it or its tray icon.
- **Show or hide quickly:** left-click the tray icon.

## Tell it about anything

Wrap a long job. Output and exit code stay the same:

```bash
buddy run --name "Nightly simulation" --eta 25m -- python simulate.py
```

Report from a script or hook:

```bash
buddy report "Data import" --status working --eta 10m
buddy report "Data import" --status done
```

Statuses are `working`, `background`, `waiting`, `done` and `error`. Run `buddy status` to list
everything being tracked.

## How it works

- **Light.** Native code with no browser engine. It waits for the operating system to report folder
  changes instead of polling. In a short test on one laptop it used under 0.5% of one CPU core and
  about 10 MB of memory.
- **Private.** It makes no network connections and doesn't read your prompts or code. It reads
  session status files and process names, and keeps its own small log of session names and states in
  `~/.ai-service-buddy`.
- **Honest.** Estimates are shown as rough time left, never a countdown. Claude Code's session files
  are undocumented and may change, so anything it can't interpret shows up as unknown.

The `buddy-core` crate holds the tracking logic, adapters and sprites. Each operating system gets a
thin shell around it, and an adapter only has to translate a tool's signals into one shared list of
activities.

## Roadmap

- Hover list of sessions, with rough time estimates learned from your history
- Estimates declared by agents on long jobs
- A "possibly stuck" warning
- macOS menu bar version
- Adapters for more agents
- More characters
- Simple phone notifications
- Start with Windows, and an installer

## License

[MIT](LICENSE). AI service buddy is an independent project and isn't affiliated with or endorsed by
Anthropic or any other AI company. Product names are used only to describe compatibility.
