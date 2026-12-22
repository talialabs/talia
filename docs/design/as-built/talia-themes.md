# talia-themes

The themes this environment publishes and the theme, mode and sidebar row layout it gives its clients as defaults (upstream's `environmentTheme.ts`).

## What exists

- Theme files of `<state>/themes`, read with upstream's limits, links not followed. A client that asks for them (`environmentThemes`) is sent them on `subscribeServerConfig` and again when the folder changes; the capability `environmentThemes` is announced.
- `dyn EnvironmentThemes` (kernel): publishing a theme and setting the defaults, behind `t3_theme_read` and `t3_theme_set`. A publish that is not served, or whose defaults cannot be saved, is undone.
- `rules.rs`: what a theme file, its CSS and a row layout may be. `upstream/make.mjs` writes `data/themes.json` (the guide and the names) and the CSS and layout verdicts the tests compare with; talia-mcp compares 19 calls of the two tools.

## Not built

- Background images are not served (`environment-theme-background`), so clients are not told of them; `t3_theme_read` says a theme has one.
- No lock against another process that publishes (upstream's `proper-lockfile`): talia has no `theme` command.
