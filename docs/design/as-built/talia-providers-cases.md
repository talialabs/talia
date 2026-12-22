# Upstream's cases about the provider list, against talia

Checked at team/agents a182b2f88. One line a case of upstream's own test
files (`apps/server/src/provider/`), by the line it starts on.

- **same**: a test or scenario of talia shows it (named).
- **read**: the code does the same; no test shows it.
- **different** / **missing**: said why.
- **n/a**: does not apply to talia.

"oracle" is `merge::tests::what_stays_of_the_last_snapshot_is_upstreams`
(upstream's `mergeProviderSnapshot` run over 384 pairs). "upstream" is
`tests/it/upstream.rs` (upstream's real server over the same scripted CLIs).

## ProviderRegistry.test.ts

| Line | Case | Verdict |
|---|---|---|
| 623 | account and model list of the app-server | same: talia-codex `the_models_are_those_of_the_account` (kept login); read for the person's own |
| 680 | unauthenticated when the app-server wants OpenAI auth | read |
| 707 | ready with unknown auth when it does not | read |
| 725 | version of a too old Codex | read |
| 761 | keeps the built-in slash commands when the probe fails | read |
| 779 | no version from another program's `--version` | read |
| 796 | slash commands before the first probe | read |
| 809 | folder catalogs pending when the machine's models change | read (`Folders::expire`) |
| 877 | workspace skills, commands and options beside the machine's | same: upstream `a_folder_has_upstreams_skills_and_commands` |
| 1014 | keeps models when a refresh returns none | same: oracle |
| 1073 | keeps an ACP Registry catalog | same: oracle (was different) |
| 1127 | keeps a cached select default | same: oracle |
| 1169 | drops Cursor models | same: oracle |
| 1206 | a ready catalog is `modelsRetained` for one failed check | same: oracle |
| 1258 | keeps Kiro and Claude models a ready probe can omit | same: oracle (Kiro was different) |
| 1291 | drops a Claude gateway model | same: oracle |
| 1334 | stale OpenCode models | same: oracle (was different, with its commands and skills) |
| 1459 | Pi inventories | same: oracle (was different) |
| 1476 | rebuilds a driver environment after a late PATH | n/a: the login shell's PATH is taken up before any provider exists |
| 1695 | removals stay across failed refreshes and restarts | different: no status cache on disk, so a restart starts empty |
| 1808 | a check that ended before boot wins over the cache | n/a: no cache |
| 1916 | models go after sign-out, disable, uninstall, empty refresh | same: oracle |
| 1977 | saved Google account through restart health checks | same: oracle (`carrySavedAntigravityAccount` was missing); over a restart talia keeps it in `talia-catalog.json` |
| 1994 | missing capabilities come from the last snapshot | same: oracle |
| 2044 | model caches go only for an explicit model refresh | different, repaired: `refreshModels` did nothing for Antigravity. refresh `models_asked_for_anew_are_learnt_before_the_answer` |
| 2287 | a second request for a folder being scanned gets its result | same: refresh `a_folder_is_scanned_once` |
| 2395 | rebuilds only instances whose CLI is missing | n/a: as 1476 |
| 2501 | scans a folder that came back during its fallback scan | missing: no `scanCwd`/`fallbackCwd` for a deleted worktree |
| 2529 | no scan for a provider without workspace models | read |
| 2545 | rescans a folder that a session asks to have rescanned | different: a Claude session that starts has a read folder read again (`talia-claude`, `a_session_that_starts_has_its_folder_read_again`). It goes through `rescan_folder`, which also checks the account again and has the other instances forget the folder, where upstream only reads the folder; a folder still being read for the first time is not read again; no `workspaceRescannedAt` |
| 2565 | rescans a folder T3 itself changed | missing: worktree setup scripts |
| 2579 | scans `scanCwd` for a missing folder | missing: as 2501 |
| 2690 | one untargeted refresh shared | same: refresh `refreshes_at_the_same_time_share_one_check` |
| 2822 | the enriched snapshot streams before the manual refresh returns | read |
| 2949 | OpenCode removals are authoritative | same: oracle |
| 3084 | the cached list when a manual refresh fails | read |
| 3174 | a failed or `unchanged` update state goes once current | different, repaired: it stayed until the next update. `an_update_that_failed_is_forgotten_once_the_program_is_current` |
| 3203 | a changed Codex `binaryPath` is probed again | same: feature `the_task_checks_at_the_start_and_when_the_settings_change` (a changed entry is a new one) |
| 3342 | a replaced instance's changes are ignored | read |
| 3475 | Claude's version and capability checks run at once | read |
| 3504 | adds models Claude Code reports | same: upstream, whose scripted CLI reports gateway models |
| 3571 | skills unscanned until the composer asks | same: upstream `a_folder_has_upstreams_skills_and_commands` |
| 3609 | a logged-out CLI is unauthenticated | same: upstream `signed_out` |
| 3633 | ready with an empty first-party account behind an endpoint | same: upstream `endpoint` |
| 3672 | the settings' endpoint before the process's | same: upstream `endpoint_in_settings` |
| 3714 | logged out when the endpoint is Anthropic's | same: upstream `anthropic_endpoint` |
| 3745 | an API key install without a token source | same: upstream `signed_out_with_key` |
| 3771 | a CLI that says nothing of its account is authenticated | read |

## providerMaintenanceRunner.test.ts

| Line | Case | Verdict |
|---|---|---|
| 307 | runs the allowed update and records success | same: maintenance `an_update_runs_the_installer_and_checks_what_it_left` |
| 346 | updates a day old release by itself when idle | missing on team/agents; built on `feat/auto-update-joined` |
| 496 | a work lease shows as machine work | missing on team/agents; with 346 |
| 514 | runs without the AppImage runtime | different, repaired: an agent's own updater got it. `an_updater_does_not_see_the_appimage_the_server_runs_from` |
| 570 | Homebrew fails a stalled download | same: `homebrew_runs_at_home_with_download_limits_under_the_shared_lock` |
| 618 | a managed runtime update without a command | on `feat/provider-update-2` |
| 678 | skips only a successful fresh current probe | same: "Already up to date" tests in `updates.rs` |
| 756 | records the output of a failure | same: `a_failed_installer_is_quoted` |
| 840 | `unchanged` when still outdated | read |
| 869 | lets a slow installer run | read (no limit) |
| 900 | one update of a provider at a time | read |
| 947 | holds every instance of the installation | same: `idle_agents_stop_and_none_starts_while_the_program_is_replaced` |
| 1019 | goes on when the caller leaves | same: `an_update_goes_on_when_its_caller_leaves` |
| 1092 | win32 `npm.cmd` | n/a: no Windows |
| 1172 | OpenCode update on the refreshed installation | same: `an_installation_that_changed_during_the_wait_is_left_alone` |
| 1309 | refuses an incompatible latest and unapproved targets | same for latest: `a_release_that_talia_cannot_run_is_neither_offered_nor_installed`; installing an approved version is missing (version policies) |
| 1398 | refuses when the lookup fails | same: `updates.rs` |
| 1464 | looks again after waiting | same: `an_installation_that_changed_during_the_wait_is_left_alone` |
| 1604 | fails a manual update when busy, drops an automatic one | same for manual: `nothing_is_installed_under_a_working_agent`; automatic as 346 |

## AntigravityProvider.test.ts

| Line | Case | Verdict |
|---|---|---|
| 222 | flattens the agent's option groups | same: antigravity protocol `catalog` |
| 246 | thinking levels per model | same: `catalog.rs` |
| 291 | no probe while disabled | read |
| 311 | `initialize` is the proof of installation | different on purpose: with nothing known talia opens a session to learn the account |
| 342 | Auto only while advertised | read |
| 398 | session metadata and commands without another probe | read |
| 431 | account metadata goes on an auth failure | read |
| 467 | live model choices replace, an empty catalog is taken | read |
| 509 | a session's changes do not overwrite the defaults | read |
| 690 | account metadata stays when a health check fails | read |
| 716 | a missing program told from a failing one | read |
| 756, 792 | workspace and bundled skills | T64's |
| 824 | limits published, kept, cleared on sign-out | same: antigravity usage `withdrawn_access_and_a_sign_out_...` |
| 894 | never the old account's limits under a new one | same: `another_sign_in_drops_the_old_accounts_limits` |
| 926 | the CLI sign-in message and manual refresh | read |
| 962 | only a person's refresh reads the quota within the interval | same: `agy_is_asked_again_after_five_minutes_a_new_account_or_a_person` |
| 1022 | ready while the quota read is pending | same: `a_client_that_asks_of_itself_waits_for_nothing` |
| 1051 | revoked usage access | same: `withdrawn_access_and_a_sign_out_...` |
| 1140 | checks again after one failed periodic check | same: refresh `one_failed_check_keeps_the_models` |

## AntigravityDriver.test.ts and AntigravityRuntimeHealth.test.ts

| Line | Case | Verdict |
|---|---|---|
| 432 | refreshes the chosen program; chat only | same: antigravity usage `a_refresh_of_the_models_asks_agy_anew` |
| 556, 923 | linked global skills, `~` in `skills.json` | T64's |
| 637 | a session's own thread and MCP variables | T72's (adapter) |
| 712 | refuses a session and a refresh on a too old `agy` | refresh same: `a_refresh_of_the_models_asks_agy_anew`; a session is not refused (T72's) |
| 753 | a refresh that finds nobody signed in clears the account | same: as 432 (the refresh was missing) |
| 773, 796, 957, 1074 | outdated runtime and `agy` updates | on `feat/provider-update-2` |
| 871 | a disabled instance offers no update | read |
| 1052 | no managed install with a custom `binaryPath` | read |
| 1113 | keeps the catalog when the program cannot be found | different: a check that finds no program shows no models (they stay on disk) |
| 1130 | says that Node.js is missing | n/a: talia runs `agy` itself |
| 1149 | never shows unknown details of an agent's error | read |
| 1182 | removes a former server's temporary folders | read |
| 1217 | discovers thinking levels | same: `catalog.rs` |
| 1258, 1309 | 1.3 manifest default, catalog default levels | read |
| 1490, 1505, 1522 | usage without access or with a key | same: `without_access_nothing_of_the_login_is_read_or_shown` |
| Health 127 | an unversioned override after an upgrade | read |
| Health 166 | an incompatible `agy` on the PATH recovers | read |

`antigravityUsageReader.test.ts` is the usage statistics' reader
(talia-usage), not the provider list.

## AntigravityAuth.test.ts (talia-sign-ins)

| Line | Case | Verdict |
|---|---|---|
| 176 | code sign-in, then a fresh process | same: `a_pasted_code_signs_in_and_the_models_are_known` |
| 212 | remote flow private, waits for discovery | same: `it_goes_through_upstreams_states` |
| 247 | a callback answered 200 is not a sign-in | same: `it_goes_through_upstreams_states` |
| 266 | says when the agent cannot reach Google | read |
| 290 | keeps the expired message | read |
| 302 | direct or cached completion | same: `it_goes_through_upstreams_states` |
| 314 | rejects a mismatched callback | same: `only_an_answer_to_this_sign_in_is_brought_to_the_agent` |
| 336 | a delivery that fails after the client left | read |
| 366 | cancel closes the process | same: `giving_up_ends_the_login` |
| 384 | survives a subscriber that leaves | read |
| 400 | sign-out closes admission and processes first | same: `signing_out_is_the_agents_own_and_forgets_the_models`, `no_session_opens_while_it_changes` |

## AntigravityInstallation.test.ts (talia-install)

| Line | Case | Verdict |
|---|---|---|
| 273 | replaces a runtime from before the CLI | n/a: talia never installed one |
| 381 | rejects unsafe archive members | same: `tree.rs` tests |
| 404 | background update checks switched off | read |
| 436, 452 | removal offered by what the versions folder holds | read |
| 474 | a withdrawn release is not activated or started | on `feat/provider-update-2` |
| 554 | follows `active.json` changed from outside | read |
| 640 | releases from Google's CLI channel | same: install `installs_the_newest_release_and_tells_each_step` |
| 723 | verifies before activating | same: `a_program_that_is_not_what_was_asked_for_is_not_installed` |
| 769 | resumes a download | same code as `a_download_fails_at_once_or_goes_on_where_it_broke_off` |
| 827 | rejects a checksum mismatch first | same: `a_download_that_does_not_match_is_not_installed` |
| 853 | says a verification timed out | read |
| 910 | cancel waits for the processes | same: `a_download_can_be_cancelled` |
| 960 | one install for all callers | read |
| 1005 | accepts only `agy` | read (`launch.rs`) |
| 1104 | chosen, then PATH, then managed | same: antigravity `resolve.rs` |
| 1370, 1413 | no environment per PATH entry; leased releases stay usable | read |
| 1450 | a named path is not removed | same: `a_runtime_that_an_instance_names_is_kept` |
| 1490 | Windows EPERM | n/a |
| 1539 | locked releases, reinstall recovers | read |
