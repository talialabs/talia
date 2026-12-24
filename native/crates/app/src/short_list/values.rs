//! The short list's sizes, gaps, shares and times, as the `refurnish` fork of the web app has
//! them at `121103fdb0`. Written by `native/scripts/short-list-values.mjs` from its sources
//! (sha256 of them: 4dbac8445b8e097dae2f3d807db9f642); not by hand.

// The list.

/// Between two rows, and between a row and a heading. `Sidebar.tsx:4146`.
pub(super) const BETWEEN: f32 = 1.0;
/// Around the list. `index.css:140`.
pub(super) const LIST_INSET: f32 = 8.0;
/// `--radius`, of which a row's corner is what `CORNER_LESS` leaves. `index.css:1339`.
pub(super) const CORNER: f32 = 8.0;
/// `rounded-md`. `index.css:344`.
pub(super) const CORNER_LESS: f32 = 2.0;
/// The room between Pinned and the first group, where a group is pinned. `SidebarListMarkers.tsx:91`.
pub(super) const AFTER_PINNED: f32 = 18.0;
/// The list fades out so far towards an edge it runs on past. `sidebar.tsx:834`.
pub(super) const FADE: f32 = 12.0;

// The first row.

/// Search, the project filter, a new thread. `SidebarThreadHeader.tsx:197`.
pub(super) const TOOL: f32 = 28.0;
/// The open search field. `SidebarThreadHeader.tsx:75`.
pub(super) const FIELD: f32 = 32.0;
/// `SidebarThreadHeader.tsx:75`.
pub(super) const FIELD_GAP: f32 = 8.0;
/// `SidebarThreadHeader.tsx:77`.
pub(super) const FIELD_ICON: f32 = 16.0;
/// The clock and the cross in it. `SidebarThreadHeader.tsx:110`.
pub(super) const FIELD_SIGN: f32 = 12.0;
/// Between Forward and the field. `classicLayout.css:842`.
pub(super) const AFTER_WAYS: f32 = 6.0;

// A heading of a section.

/// `collapsible-section-header.tsx:32`.
pub(super) const HEADING: f32 = 32.0;
/// `SidebarListMarkers.tsx:161`.
pub(super) const HEADING_OUT: f32 = 2.0;
/// `collapsible-section-header.tsx:33`.
pub(super) const HEADING_IN: f32 = 8.0;
/// `SidebarListMarkers.tsx:127`.
pub(super) const COUNT_GAP: f32 = 6.0;
/// The number beside the word. `SidebarListMarkers.tsx:127`.
pub(super) const COUNT_INK: f32 = 0.8;
/// `collapsible-section-header.tsx:32`.
pub(super) const HEADING_SIZE: f32 = 12.0;
/// `collapsible-section-header.tsx:32`.
pub(super) const HEADING_LINE: f32 = 16.0;
/// The word of a closed section. `collapsible-section-header.tsx:35`.
pub(super) const CLOSED_INK: f32 = 0.6;

// A row.

/// Every row has two lines. `sidebarRowLayout.ts:78`.
pub(super) const ROW: f32 = 46.0;
/// `classicLayout.css:860`.
pub(super) const ROW_IN: f32 = 8.0;
/// `SidebarThreadRow.tsx:583`.
pub(super) const ROW_TOP: f32 = 6.0;
/// Between the mark and the words. `SidebarThreadRow.tsx:583`.
pub(super) const MARK_GAP: f32 = 8.0;
/// The mark's column. `SidebarThreadRow.tsx:586`.
pub(super) const MARK: f32 = 10.0;
/// `SidebarThreadRow.tsx:586`.
pub(super) const TITLE_LINE: f32 = 18.0;
/// Between the title and what stands at its end. `SidebarThreadRow.tsx:590`.
pub(super) const TITLE_GAP: f32 = 8.0;
/// `SidebarThreadRow.tsx:591`.
pub(super) const PIN_GAP: f32 = 6.0;
/// `SidebarThreadRow.tsx:597`.
pub(super) const SECOND_LINE: f32 = 16.0;
/// `SidebarThreadRow.tsx:597`.
pub(super) const SECOND_GAP: f32 = 6.0;
/// `index.css:227`.
pub(super) const TITLE_SIZE: f32 = 13.0;
/// Everything in a row but its title. `index.css:228`.
pub(super) const SMALL_SIZE: f32 = 11.5;
/// Its colour goes from one to the other in so many seconds. `SidebarThreadRow.tsx:565`.
pub(super) const TITLE_FADE: f32 = 0.15;
/// The title of a row that asks for nothing. `SidebarThreadRow.tsx:570`.
pub(super) const QUIET_INK: f32 = 0.8;
/// How far a row stands in under its group's heading. `SidebarThreadRow.tsx:2248`.
pub(super) const INSET: f32 = 18.0;

// The marks.

/// `SidebarThreadRow.tsx:1038`.
pub(super) const DOT: f32 = 6.0;
/// `SidebarThreadRow.tsx:1022`.
pub(super) const RING: f32 = 10.0;
/// `SidebarThreadRow.tsx:1022`.
pub(super) const RING_INK: f32 = 0.25;
/// A quarter of the ring, while it turns. `SidebarThreadRow.tsx:1024`.
pub(super) const RING_ARC: f32 = 0.8;
/// `SidebarThreadRow.tsx:1011`.
pub(super) const NO_WIFI: f32 = 12.0;
/// One turn of the ring, in seconds (`animate-spin`). `SidebarThreadRow.tsx:1024`.
pub(super) const TURN: f32 = 1.0;
/// How often a second the ring is drawn while it turns. Without a rate the window would draw at the
/// display's for as long as any agent works.
pub(super) const TURN_RATE: f32 = 24.0;

// The second line.

/// The project's. `SidebarThreadRow.tsx:2343`.
pub(super) const ICON: f32 = 14.0;
/// At most so much of the line is the title of the thread below that asks. `SidebarThreadRow.tsx:2350`.
pub(super) const CHILD_PART: f32 = 0.5;
/// `SidebarThreadRow.tsx:2347`.
pub(super) const CHILD_GAP: f32 = 4.0;
/// At most so much of the line is the machine's name. `SidebarThreadRow.tsx:2370`.
pub(super) const MACHINE_PART: f32 = 0.4;
/// And the badges that take its place. `SidebarThreadRow.tsx:2370`.
pub(super) const BADGES_PART: f32 = 0.6;
/// `SidebarThreadRow.tsx:2377`.
pub(super) const BADGES_GAP: f32 = 6.0;
/// `classicLayout.css:967`.
pub(super) const BADGES_INK: f32 = 0.8;
/// In seconds. `classicLayout.css:963`.
pub(super) const BADGES_FADE: f32 = 0.1;
/// In the dark a selected row has so much of the open one's ground. `index.css:1501`.
pub(super) const SELECTED_PART: f32 = 0.636;

// What stands at the end of the title.

/// `SidebarThreadRow.tsx:1728`.
pub(super) const PIN: f32 = 12.0;
/// `SidebarThreadRow.tsx:1714`.
pub(super) const PIN_INK: f32 = 0.65;
/// `SidebarThreadRow.tsx:2124`.
pub(super) const CONTROL_IN: f32 = 6.0;
/// `SidebarThreadRow.tsx:2124`.
pub(super) const CONTROL_GAP: f32 = 4.0;
/// Settle reaches so far over the row's inner edge. `SidebarThreadRow.tsx:2124`.
pub(super) const CONTROL_OUT: f32 = 6.0;
/// `SidebarThreadRow.tsx:2133`.
pub(super) const CONTROL_ICON: f32 = 14.0;
/// Beside "Discard draft" of a new thread. `SidebarDraftBlock.tsx:240`.
pub(super) const DISCARD_IN: f32 = 4.0;

// A row of Snoozed and Settled.

/// `SidebarThreadRow.tsx:2489`.
pub(super) const SLIM: f32 = 36.0;
/// `SidebarThreadRow.tsx:2489`.
pub(super) const SLIM_IN: f32 = 10.0;
/// `SidebarThreadRow.tsx:2489`.
pub(super) const SLIM_GAP: f32 = 10.0;
/// `SidebarThreadRow.tsx:2517`.
pub(super) const SLIM_ICON: f32 = 16.0;
/// `SidebarThreadRow.tsx:2573`.
pub(super) const WAKE_ICON: f32 = 12.0;
/// `SidebarThreadRow.tsx:2571`.
pub(super) const WAKE_GAP: f32 = 4.0;

// A group.

/// `SidebarThreadGroup.tsx:389`.
pub(super) const GROUP: f32 = 32.0;
/// `SidebarThreadGroup.tsx:433`.
pub(super) const GROUP_IN: f32 = 8.0;
/// Of a group that is a section. `SidebarThreadGroup.tsx:436`.
pub(super) const GROUP_GAP: f32 = 6.0;
/// `SidebarThreadGroup.tsx:468`.
pub(super) const GROUP_ICON: f32 = 14.0;
/// Of one in Pinned. `SidebarThreadGroup.tsx:445`.
pub(super) const PINNED_GROUP_GAP: f32 = 8.0;
/// `SidebarThreadGroup.tsx:468`.
pub(super) const PINNED_GROUP_ICON: f32 = 16.0;
/// A group's emoji, as a share of its square. `ProjectFavicon.tsx:248`.
pub(super) const EMOJI: f32 = 0.8;
/// A group's letters, as a share of its square of 16. `ProjectMonogram.tsx:39`.
pub(super) const LETTERS: f32 = 0.516;
/// `SidebarThreadGroup.tsx:448`.
pub(super) const PINNED_GROUP_INK: f32 = 0.75;
/// `SidebarThreadGroup.tsx:461`.
pub(super) const CHEVRON: f32 = 12.0;
/// The name of a closed group with something in it that waits. `SidebarThreadGroup.tsx:442`.
pub(super) const ASKS_INK: f32 = 0.8;
/// How far the button of the group's menu stands from the edge. `SidebarThreadGroup.tsx:558`.
pub(super) const GROUP_MENU: f32 = 4.0;

// While a row is dragged.

/// Between the sign and the word for what letting go does. `SidebarThreadRow.tsx:1548`.
pub(super) const VERB_GAP: f32 = 4.0;
/// `SidebarThreadRow.tsx:700`.
pub(super) const VERB_ICON: f32 = 12.0;
/// `SidebarThreadRow.tsx:1518`.
pub(super) const LIFTED_LINE: f32 = 0.1;
/// `SidebarThreadRow.tsx:1518`.
pub(super) const LIFTED_TINT: f32 = 0.05;
/// The box of a section that is empty. `SidebarListMarkers.tsx:67`.
pub(super) const SLOT: f32 = 36.0;
/// `SidebarListMarkers.tsx:67`.
pub(super) const SLOT_TINT: f32 = 0.05;
/// Where the row goes there. `SidebarListMarkers.tsx:68`.
pub(super) const SLOT_TINT_THERE: f32 = 0.1;
/// The word Settled, while the row goes elsewhere. `collapsible-section-header.tsx:7`.
pub(super) const SETTLED_INK: f32 = 0.8;

// The button that shows more.

/// `Sidebar.tsx:429`.
pub(super) const MORE: f32 = 36.0;
/// `Sidebar.tsx:4685`.
pub(super) const MORE_ICON: f32 = 16.0;
