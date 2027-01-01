# The design system of the native app

Which part and which number to take. The web app (T3 Code, at the commit `WEB` in
`native/crates/parts/src/values.rs`) is the model; refurnish lies on top for buttons, menus and what
floats. How a part is built, moves and is tested: `native/crates/parts/README.md`.

**The rule:** take the part. Where there is none, take the named values. A number typed in a view is a
mistake, unless a comment says why. Tests hold the count of what is still typed (at the end).

## Which part when

| You need | Take | In the web app |
| --- | --- | --- |
| a button with words | `button::Button`. `Default` for the one thing to do here, at most one in a card or dialog; `Secondary` for "Cancel" beside it; in a row of the settings and beside a group's heading `group::row_action`, in the app `settings_page::row_button`: grey and `Compact`, and `DestructiveOutline` for what takes away at once; `Ghost` in toolbars; `Destructive` only where it deletes at once, as in the question before it | `ui/button.tsx` |
| an icon alone | `button::IconButton`, with a name; the pointer is told it too, or `.help(...)` where that says more | `ui/button.tsx` |
| words alone that are pressed | `link::Link`: a line under the pointer, no room around it | `ui/button.tsx`, `link` |
| on or off, at once | `switch::Switch` | `ui/switch.tsx` |
| on or off, in a form or for many rows | `checkbox::Checkbox` | `ui/checkbox.tsx` |
| one of two to five that are all seen | `choices::Segmented`; `.fill()` in a form, where they share the whole width. More than five, or no room for them: a select | `ui/toggle-group.tsx` |
| one of many icons, emoji or colours, in rows | `picks::Picks` | `settings/ProjectIconPickerDialog.tsx` |
| several of a few, or one alone that stays pressed | `choices::Chips` | `ui/toggle-group.tsx`, `detached` |
| one of a few with a picture or a sentence each, as the one question of a dialog or a step | `choice_card::ChoiceCard` in `choice_card::one_of`, short names in `choice_card::two_across`, with a large picture each (`.above`) in `choice_card::pictures`; `.many()` where several can be on | `settings/AddProviderInstanceDialog.tsx` |
| a menu, a list to choose from | `menu::menu` with `menu::Row`; not yet one with a second menu | `ui/menu.tsx` |
| a list to choose from with a search field | `searched::Searched` | `ui/combobox.tsx` |
| what is chosen, on a button that opens the list | `select::button` | `ui/select.tsx` |
| a select on a page of the settings | `select::outlined`: always with a line | `ui/select.tsx`, `default` |
| several settings, each a row with its own control, under a heading. Not pressed as a whole: that is a `ChoiceCard` | `group::Group`; in the app `settings_page::group` | `settings/settingsLayout.tsx`, `SettingsSection` |
| a list or a page with nothing in it | `empty::Empty`: `notice` where it was narrowed to nothing or cannot be read, `page` with tiles where nothing is there yet. While it loads: the ghost of its rows, `pull_list_rest_view::loading` for issues and pull requests | `ui/empty.tsx`, `PageEmptyState.tsx` |
| something that floats at what opened it | `popover::popover` | `ui/popover.tsx` |
| a count, a state or a kind in one or two words, not pressed | `badge::Badge`. `Plain` for a count or a kind; `Outline` where the ground is grey or several stand together; `Of(colour)` for a state, with a colour of `Look`; `Label(colour)` for a label somebody made, with its colour or `None`, the only one that is cut. `.help(...)` where the words are short for more. 18 high; `Small` in a row of small words, `Large` beside a title | `ui/badge.tsx` |
| the keys that do the same, in a line that says what they do | `keys::Keys`, `.alone()` for a list of keys on a page. Behind a button's words the button's `shortcut`, in a tooltip `help_keys` | `ui/kbd.tsx` |
| help under the pointer | `.help(...)`, which looks as `tooltip` says | `ui/tooltip.tsx` |
| the arrow of what folds | `fold::chevron` | `ui/collapsible.tsx` |
| a list whose rows come, go and move | `list::Rows` | `Sidebar.motion.ts` |
| something to fill in, to choose from or to read, over the window | `dialog::Dialog`; `.in_page(…)` for the one that stands in a page's own flow and holds nothing back | `ui/dialog.tsx` |
| the steps of a window that has several | `steps::steps`; in the app `Look::steps` | `ui/wizard.tsx`, `WizardSteps` |
| a question before something is done | `dialog::Question`, and `keys::act` for what it does; `by_itself` where no press just now opened it | `ui/alert-dialog.tsx` |
| a message over the window, the offer to undo | `notice` | `ui/toast.tsx` |
| a surface that changes its size | `surface::Surface` | only refurnish: `chat/ComposerActivityPill.css` |

Buttons that stand in one line have one size. The usual one is 28 high; 24 is for toolbars and chips.

**Being built now**, each by somebody else. Do not make another one by hand:

| Part | In the web app |
| --- | --- |
| the icon buttons of the thread and the composer | `ui/button.tsx` |
| the icon of a project | `ProjectFavicon.tsx` |

**Missing.** Until they are there, copy the place named here and no other:

| Part | What it is for | Copy | In the web app |
| --- | --- | --- | --- |
| field | a name, what is typed, a note or a fault | the kit's `TextInput` | `ui/input.tsx` |
| pressed row | a whole row or card that is pressed | | |

## The scales

All in `talia_native_parts::values`, which `native/scripts/part-values` reads out of the web app's code. Lines are of
`apps/web/src/index.css` where no file is named.

### Corners, by what has them

| Value | Points | What has it | From |
| --- | --- | --- | --- |
| `MODEL_TAG`, `CARD_PICTURE` | 3 | the word "new" at a model; a small picture in a card | :1050, :1061 |
| `KBD`, `JOINED`, `CARD_ROW` | 4 | a key in a control (a button, a field) or in what floats (a menu, a dialog, a tooltip), a checkbox; the corner where two messages meet; a row of a list in a card | :1051 with :1765 and :1769, :1064, :1060 |
| `BADGE` | 5 | a badge; a key that stands by itself on a page | :1052, `ui/kbd.tsx:21` |
| `CHIP` | 6 | a row in a panel, a chip | :1053 |
| `ITEM` | 7 | one of several beside each other, a tooltip | :1054 |
| `CONTROL` | 8 | a button, a field, a well with an address or a text in it | :119 |
| `PROJECT_ICON`, `COMPOSER_PILL` | 9 | the large icon of a project; what sends | :1071, :1068 |
| `ROW_CARD`, `BASE` | 10 | a small card: a row that is a card, a card in a card, a notice | :1062, :2907 |
| `CARD_INNER` | 11 | what fills a card inside its line | :1058 |
| `CARD` | 12 | a card, a menu, what else floats | :1056 |
| `PANE` | 14 | a pane, a dialog that is still made by hand | :1065 |
| `DIALOG_ROUND` | 16 | a dialog: the part has it | refurnish, :1339 |
| `COMPOSER`, `TRAY` | 17, 18 | the message field, the tray around it | :1067, :1044 |
| `DETAILS` | 20 | the card with a thread's details | :1070 |

What lies inside something round has its corner less the room between them. What is a circle or a pill
has half its height: `size / 2.0`.

### Words

Views take the styles of `look.rs`, which are made from these.

| Style | Size, weight | For | Value | From |
| --- | --- | --- | --- | --- |
| `group::heading` | 16, 600 | the heading of a group of settings | `GROUP_TITLE` | `settings/settingsShell.css:10` |
| `HEADING` | 18, 600 | the title of a page | `TEXT_HEADING` | `ui/standalone-page.tsx:82` |
| `TITLE` | 14, 500 | the name of a setting, a card, a row | `TEXT_LABEL` | :205 |
| `BODY` | 14, 400 | what is read | `TEXT_BODY` | :206 |
| `SMALL_MEDIUM` | 13, 500 | what is pressed or chosen | `TEXT_CONTROL` | :825 |
| `SMALL` | 13, 400 | what explains a setting | `TEXT_CONTROL` | :825 |
| `TINY_MEDIUM`, `TINY` | 12, 500 or 400 | a time, a branch, a count | `TEXT_META` | :207 |
| `BADGE` | 8, 700 | a letter on an icon | `TEXT_LETTER` | :811 |

The web app has four more, without a style here: `TEXT_TITLE` 22 (:203), `TEXT_DIALOG` 15
(`ui/dialog.tsx:332`), `TEXT_CAPTION` 11 for badges (:208), `TEXT_MICRO` 10 for small ones (:209).

### Room, icons, heights

- **Room:** steps of 4 (`STEP`). Between an icon and its words 6 or 8, between rows 4, in a card 16 at
  the sides and 12 over and under, in a dialog 16, between groups of settings 28 (`GROUP_APART`). A dialog keeps 16 from the
  window's edge.
- **Icons:** 12 in a badge and beside 12 point words (`SIGN_SMALL`, `ui/badge.tsx:8`), 14 usually
  (`SIGN`, `ui/select.tsx:91`), 16 alone or beside 14 point words (`SIGN_LARGE`, `ui/menu.tsx:142`).
  In a button the button decides.
- **Heights:** a badge 18, small 16, large 22 (`BADGE_HIGH`, `BADGE_LOW`, `BADGE_TALL`,
  `ui/badge.tsx:16-19`); a control 28 (`CONTROL_HIGH`) and a row of a list 32 (`ROW_HIGH`), both
  refurnish's; buttons 20, 24, 28, 32, 36 (`button::Size`).
- **Behind a dialog:** black, 30 % in a light window (`SCRIM`, :3121), 60 % in a dark one (`SCRIM_DARK`,
  :3263) and under black chrome (:5785), without a blur. The kit has it as `c.scrim`.
- **Colours** are those of `Look`, which follows light, dark, contrast and themes. A view names none.

## Where talia differs on purpose

- **Buttons, menus and tooltips are refurnish's**, words on pages are the web app's. So a menu's words
  are refurnish's 13 and not the web app's.
- **`Outline` is a button with a line**, which refurnish fills.
- **The title of a page is 18.** The web app has 22 for one that stands alone and 18 for the title of a
  card that does; the app's pages stand beside a sidebar.
- **`ACCOUNT` is 9 points**, a size the web app has only as a least one.

- **Keys are the tooltip's**, which is refurnish's: 20 high, filled, without a line. The keys that are held
  are signs on a Mac and words elsewhere; Enter and Esc are words everywhere, as in the web app. In a
  narrow row a whole binding stands in one cap, as there. Behind a line of a menu or of the command
  palette the binding is bare words, as the web app's `CommandShortcut`, and no cap.
- **`Outline` of a badge** has the app's flat line.
- **The word "New" at a model** is no badge, as in the web app: smaller, with its own corner (`MODEL_TAG`).

## Where talia differs and should not

Seen, not changed yet: each of these changes a picture.

| Today | The web app |
| --- | --- |
| behind a dialog that is made by hand mostly 35, 25 or 20 %, the same in light and dark; 20 and 45 % at the palette, the folders and the recent threads | `SCRIM` 30 %, `SCRIM_DARK` 60 % |
| signs by hand, in `layout_editor_view.rs` and `pull_comment_view.rs` | `Badge` |
| buttons by hand with a corner that is not that of their size, as 28 high with 7 | that of `button::Size`: 8, but 6 for `Compact` and 4 for `Micro` |
| lists that float with corner 10 | 12 |

## What may only become less

A test is red when a file has more of these than its list says; fewer is never red.
`native/scripts/by-hand <files>` lowers them to what is there: run it after moving something over, with the
files you changed, so that two pull requests do not meet in lines neither is about. Without files it does all.
How many are left of each says `native/scripts/by-hand --sum`: no number stands here, as each change would
have to write it anew.
What stays by hand on purpose says so behind its number, as a dialog that fills the window: the script keeps
these words.

| What | List in `native/crates/app/tests/it/` |
| --- | --- |
| corners that are typed | `by_hand.txt`, `corner` |
| a badge's corner outside of `Badge` | `badge` |
| a key's corner outside of `Keys` | `keys` |
| sizes of words that are typed | `words` |
| colours that are typed, also black and white seen through | `colour` |
| dialogs | `dialog` |
| radios and their groups, and buttons by hand that stay pressed | `choice` |
| buttons | `buttons_by_hand.txt` |
| buttons with words of 11 points | `by_hand.txt`, `small` |
| menus, lists to choose from and their rows | `menus_by_hand.txt` |

Not counted: a number that comes out of a `const` or an
`if` or is reckoned with (`6.0 / 2.0`), scenes, the colours of `look.rs`, a role that is passed to a helper
(the dialogs of `linking_view.rs`, `link_several_view.rs` and `usage_sources_view.rs`) or is set with
`.surface(...)`, and a group whose buttons are the shared `Button`. Room, icon sizes and heights have no list: most of them go
with the parts.

**What is lost asks first.** Where a press takes away something that cannot be had back, a
`dialog::Question` over the window names the thing in its title, says under it what goes with it, and
has "Cancel" and a red button that repeats the verb. Never a question inside the row, and never the press
alone.

How a value, a part or a picture is added, what to do when a list is red or a file gets another name, and what
when two changes meet: `native/crates/parts/README.md`, "Changing something here".
