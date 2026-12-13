# Peckboard UI-Gauge Plugin

Steer UI-generating agents toward **the user's taste** with a
**generate → review → learn → attach** loop:

1. **Generate** — on the UI Gauge page, pick a folder + model, optionally
   type a brief ("a settings page" — empty means the agent picks a
   representative screen), and press _Generate page_. The plugin spawns a
   temp agent session whose prompt carries every preference recorded so
   far plus a contract: design ONE self-contained HTML page (inline CSS,
   no JS), mark every meaningful region with `data-uig-id` /
   `data-uig-label`, and submit it via `ui_gauge_submit_page` with the
   matching element manifest.
2. **Review** — the page renders in a script-less same-origin frame with
   numbered pins over every marked element (document-review style). Each
   element takes a 👍/👎, a comment ("why" — the comment becomes a prompt
   line), and a ★ star. Liked elements get an auto-star suggestion; a
   starred element is screenshotted client-side (SVG foreignObject →
   canvas, downscaled) and stored as a visual reference.
3. **Learn** — the **UI preference prompt** is recomputed on every read
   from all feedback: 👍 lines become _Do_ directives, 👎 lines become
   _Avoid_ directives, starred elements are listed as fetchable visual
   references. The page shows the composed prompt, exactly what feeds
   each line, and a copy button.
4. **Attach** — toggle the prompt per **folder**. Chat sessions in an
   enabled folder receive the block as a session system prompt on their
   next turn (`session.message.before` → `set_session_system_prompt`,
   hash-guarded — the graphify pattern); toggling off removes it the
   same way. Workers are not covered: core does not fire the hook for
   worker sessions — they can call `ui_gauge_prefs` instead.

## Tools

| Tool                       | What it does                                                            |
| -------------------------- | ----------------------------------------------------------------------- |
| `ui_gauge_submit_page`     | Submit a generated page: html + element manifest + name + design notes. |
| `ui_gauge_prefs`           | The composed preference prompt + starred reference list.                |
| `ui_gauge_reference_image` | One starred element's screenshot (base64) by id.                        |
| `ui_gauge_history`         | Generated pages with their per-element feedback, newest first.          |

## Capabilities

A WebAssembly component (Rust SDK); `manifest.json` requests:

- `store` — pages, per-element feedback, screenshots, folder toggles, the
  generation state and the cross-instance lease (`locks`).
- `sessions-write` — the temp generation session (`create_session`,
  `dispatch_capture`) and the preference block on chat sessions
  (`set_session_system_prompt`).
- `sessions-read` — the payloads of `session.agent.ended` and
  `session.message.before`.
- `projects` — the folder picker (`list_folders`).
- `models` — the generation model picker (`list_models`).
- `user-authority` — the UI Gauge page's signed-in routes.

Declared: the four tools above, the sidebar item, one public route (the
page) and nine signed-in routes under `/api/plugin-ui/ui-gauge/`. Up to four
calls run at once (`concurrency` 4); every read→modify→write holds the store
lease.

Hooks: `mcp.tool.invoke`, `timer.tick` (clock only — records are stamped
with the last tick's time; also runs the one-time 0.2.x data sweep),
`session.agent.ended` (marks a generation that ended without submitting),
`session.message.before` (the per-turn prompt sync),
`http.request.before` / `http.request.authed` (the page).

## Build

```bash
./build.sh
# → dist/ui-gauge.wasm (needs the wasm32-wasip2 target and peck-plugin)
```

Install `dist/ui-gauge.wasm` from the Plugins screen, or through the plugin
registry (id `ui-gauge`).

## Upgrading

1.0.0 runs on Peckboard's component plugin runtime; stored data (pages,
feedback, screenshots, folder toggles) carries over unchanged. Generated
pages render under Peckboard's plugin-page Content-Security-Policy: images,
fonts and styles from other sites do not load (the generation prompt already
asks for self-contained pages).

0.3.0 replaced the rubric/score/baseline model wholesale. The old
collections (categories, baselines, baseline images/html, evaluations)
are deleted by a one-time sweep on the first timer tick after upgrade.
