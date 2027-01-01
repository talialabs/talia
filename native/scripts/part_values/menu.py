"""A menu, and the list of a select."""

VALUES = [
    ("MENU_PAD", "Between the edge of the panel and its rows.", "calm", UI + "menu.tsx", r"overflow-y-auto p-(\d+)\"", step),
    ("MENU_WIDE", "The least width of a menu.", "calm", UI + "menu.tsx", r"min-w-\[min\((\d+)rem,", rem),
    ("MENU_ROW_PAD", "Left and right in a row.", "calm", UI + "menu.tsx", r"rounded-\(--control-radius\) px-(\d+) py-1 text-body", step),
    ("MENU_ROW_HIGH", "Over and under the words of a row, which grows with them.", "calm", UI + "menu.tsx", r"rounded-\(--control-radius\) px-\d+ py-(\d+) text-body", step),
    ("MENU_GAP", "Between the icon, the words and what is at the end of a row.", "calm", UI + "menu.tsx", r"select-none items-center gap-(\d+) text-foreground", step),
    ("MENU_ICON", "The icon of a row, and the column of its tick.", "calm", UI + "menu.tsx", r"sm:\[&>svg:not\(\[class\*='size-'\]\)\]:size-(\d+)", step),
    ("MENU_ICON_SEEN", "How much is seen of that icon.", "calm", UI + "menu.tsx", r"\[&>svg:not\(\[class\*='opacity-'\]\)\]:opacity-(\d+)", part),
    ("MENU_TEXT", "The size of a row's words, `text-body`.", "calm", CSS, r"--text-body: ([\d.]+)rem;", rem),
    ("MENU_HEAD_TEXT", "The size of a heading and of the keys at the end, `text-meta`.", "calm", CSS, r"--text-meta: ([\d.]+)rem;", rem),
    ("MENU_KEYS_APART", "How far the keys at the end stand apart, as a part of their size.", "tailwind", "theme.css", r"--tracking-widest: ([\d.]+)em;", same),
    ("MENU_RULE_SIDE", "Beside the line between two groups.", "calm", UI + "menu.tsx", r"mx-(\d+) my-\d+ h-px bg-line", step),
    ("MENU_RULE_HIGH", "Over and under that line.", "calm", UI + "menu.tsx", r"mx-\d+ my-(\d+) h-px bg-line", step),
    ("MENU_LEADS_PULL", "The arrow of a row that opens another list is this much nearer to the edge.", "calm", UI + "menu.tsx", r"<ChevronRightIcon className=\"-me-([\d.]+)", step),
    ("SELECT_PAD", "Left and right in the button of a select.", "calm", UI + "select.tsx", r"default: \"min-h-\(--control-height\) px-\[calc\(--spacing\(([\d.]+)\)", step),
    ("SELECT_GAP", "Between its words and its arrow.", "calm", UI + "select.tsx", r"justify-between gap-(\d+) border", step),
    ("SELECT_ARROW", "Its arrow.", "calm", UI + "select.tsx", r"-me-1 size-([\d.]+) opacity-", step),
    ("SELECT_ARROW_SEEN", "How much is seen of the arrow.", "calm", UI + "select.tsx", r"-me-1 size-[\d.]+ opacity-(\d+)", part),
    ("SELECT_PULL", "The arrow is this much nearer to the edge.", "calm", UI + "select.tsx", r"-me-(\d+) size-[\d.]+ opacity-", step),
    ("SELECT_WIDE", "The least width of that button.", "calm", UI + "select.tsx", r"w-full min-w-(\d+) border-transparent", step),
]
