# The sidebar's motion and interactions

What moves in the web app's sidebar, with its values, and what the app does. The reference is the web app
at `6deba9acf3` (the pin with the redesign on top, see `native/scripts/part-values`); the short list is
that of `refurnish`, which has the pin's older list motion. Files without a folder are in `apps/web/src/components`.

`=` the same, `~` differs, `-` missing. "Ours" is a decision of this app and stays.

## Rows that come, go and change place (`Sidebar.motion.ts`)

| | Web app | App |
| --- | --- | --- |
| Length, curve | 150 ms `ease-out` | = |
| A row leaves | fades until 40 % of the way, in its place: two pictures at 60 Hz | ~ gone at once: its room is, and Rune cuts what leaves off with it until it has faded (`clip_shut_exits_cold`; `StreamEdge::clip` is not asked there) |
| A row comes | is seen from 60 % on, comes with the row above it, or drops in by 40 at most | = |
| It would cross others, or go to or from Working | fades out and in | = ; in the short list to and from Snoozed and Settled, to Working where it crosses |
| It would go further than 1.5 of its height | redesign: fades out and in; pin and `refurnish`: slides | ours: slides in the short list and after a press, fades in the cards on a server's news, there by the height of a card also for lower rows, or all would fade where a heading and a row come above. With the redesign's rule all below a group that folds is gone for 0.05 s |
| More than 40 rows would fade | lands at once | = |
| A second change on the way | goes on from what is left of the way | = |
| A list scrolled down | the first row in sight stays | = |
| News of a server | moves | = |
| A group or project folder folds, "Show more" | moves | = |
| A snooze ends, results no longer count as unread | moves | = |
| A draft comes or goes | moves | = ; where the layout wraps titles, a draft of two lines counts as one |
| A shelf or section opens or closes | lands at once | = |
| Loading, a list that comes whole | lands at once | = |
| The list changes between cards and short | not in the web app | lands at once |
| Reduced motion | lands at once | = , and also in a window without the keyboard |

## Dragging (`Sidebar.drag.ts`, `Sidebar.pointer.ts`)

| | Web app | App |
| --- | --- | --- |
| Threshold | more than 6 | = |
| Escape, window blurred | cancels; the row goes back | = ; one whose place was scrolled out of the list by then is not seen going there |
| The row | itself follows the pointer, raised | ~ a copy on the pointer; the row's own place is kept empty under it |
| Neighbours | give way in 200 ms `ease` | = ; in the cards ours is the edge nearest to the upper edge of the row, by where the others stand without it. The web app takes the nearest middle by the places at pickup, which comes to the same |
| Empty sections | boxes of 36 with a dashed border, stronger under the row | ~ "Drop to pin", "Drop here", without the border; "Drop here" makes way for the row once that is there |
| What letting go does | a badge in the row | = |
| Rows it comes past | do not light up, the dragged one lies under the pointer | = ; ~ on the shelves of the cards, whose rows must hear what is let go on them |
| Out of the list | a small copy with title and count, the row goes back in 150 ms | ~ the copy, turned by 2°; the row is seen at home, faint, as soon as it has left, so nothing glides when it is let go there |
| Edge scrolling | 5 % of the height, 600 a second at most | = |
| Let go | every row slides from where it was seen, 150 ms `ease-out` | = ; a project folder lands at once |
| What was let go, on its way | has the ground of its row | = ; a row without one keeps the pointer's for the first 100 ms, then it fades: words never lie over words |
| A group of the user's | follows the pointer with its rows | ~ a copy of its heading and rows |
| A folder of another program | cover over the list | = |

## Pointer and keyboard

| | Web app | App |
| --- | --- | --- |
| Row under the pointer | its ground changes at once | = |
| Buttons of a row, and what they replace | fade in 150 ms; in the card's corner at once | = |
| Receding rows (working) | 70 %, whole under the pointer, 150 ms | = |
| Project icon | 55 % and grey (dark 40 %), whole under the pointer | = ; a project's own picture or emoji is faint but not grey, as Rune does not grey pictures. The short list has none |
| Pin of a pinned row | becomes a crossed one under the pointer | = |
| Load a thread before it is opened | after 150 ms on its row, or as the button goes down; let go 1 s after | = ; two at the most, and not while the list scrolls under the pointer |
| Press Settle, Un-settle or Wake and pull over other rows (from 6 on) | marks those of its section; letting go does it to all, Escape and leaving the list at a side nothing | = (`app/sweep.rs`); in the short list a section is what has a heading there. One "Undo" takes a settled pull back; un-settling and waking have none, as there |
| A press on a row that has just moved | is not taken for 500 ms | = |
| Shift and Ctrl selection | | = |
| Row card | 600 ms, at once within 400 ms of the last | = |
| Tooltips | 600 ms, 400 ms | = |
| The open thread is brought in sight | once per opening, not under the pointer, without gliding | = |
| Swipe of a row | none (two fingers go back and forth in the history) | none |

## Signs, foot and width

| | Web app | App |
| --- | --- | --- |
| Title that is being written anew | a light runs over it, 2.2 s in 30 steps | = (`title_light.rs`); it rests out of sight and while another app is in front, and goes out 3 minutes after the title was asked for, when a server has given it up (the web app's goes on). Not by `loop_times`: Rune ends those whenever something lands at once, as when a thread is opened. Each step draws the whole window, not the title alone: Rune does that only for words that are not cut off |
| Offer to undo | fades in 200 ms `ease-out` | = |
| Chevron | turns in 150 ms | = |
| Hide the list | the length of "Panel animations", 150 ms `ease-out` in the redesign, none as released | none until a time is chosen |
| Width | follows the pointer; a double click resets it | = |

## The gaps, in the order they are taken

1. Rows of the short list, folds, drafts and timers move (done, first pull request).
2. Dragging: the short list gives way, what is let go glides into its place or back, the cards scroll at
   their edges (done, second pull request).
3. Dragging: the cards give way to the row on the pointer, with the badge (done, third pull request).
4. A thread loads before it is opened (done, fourth pull request).
5. Settle, un-settle and wake by pulling over rows (done, fifth pull request).
6. The light over a title that is written anew (done, sixth pull request).
7. The project icon and other small things under the pointer (done, seventh pull request).
