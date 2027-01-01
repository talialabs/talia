"""What stands where a list or a page has nothing: a notice, or a page with the ghost of its rows."""

NOTICE = SIDE + "pullRequest/PullRequestListEmptyState.tsx"
PAGE = SIDE + "PageEmptyState.tsx"

VALUES = [
    ("EMPTY_HIGH", "The least height of a notice, in whose middle its words stand.", "web", UI + "empty.tsx", r"compact:\s*\"min-h-([\d.]+)", step),
    ("EMPTY_GAP", "Between its sign, its words and its buttons.", "web", UI + "empty.tsx", r"compact:\s*\"min-h-[\d.]+ gap-([\d.]+)", step),
    ("EMPTY_PAD", "The room around it.", "web", UI + "empty.tsx", r"compact:\s*\"min-h-[\d.]+ gap-[\d.]+ p-([\d.]+)", step),
    ("EMPTY_UNDER", "Between its title and its words.", "web", UI + "empty.tsx", r"\[\[data-slot=empty-title\]\+&\]:mt-([\d.]+)", step),
    ("EMPTY_SIGN", "Its sign.", "web", NOTICE, r"<Icon aria-hidden className=\"size-([\d.]+)", step),
    ("EMPTY_WIDE", "The widest its words grow.", "tailwind", "theme.css", r"--container-sm: ([\d.]+)rem", rem),
    ("EMPTY_APART", "Between two of its buttons.", "web", NOTICE, r"flex flex-wrap justify-center gap-([\d.]+)\">\{children\}", step),
    ("EMPTY_PAGE_OVER", "Over an empty page.", "web", PAGE, r"items-center gap-[\d.]+ pt-([\d.]+)", step),
    ("EMPTY_PAGE_GAP", "Between its ghost, its words and its tiles.", "web", PAGE, r"items-center gap-([\d.]+) pt-", step),
    ("EMPTY_PAGE_UNDER", "Between its title and its words.", "web", PAGE, r"max-w-120 flex-col gap-([\d.]+)", step),
    ("EMPTY_PAGE_WORDS", "The widest its words grow.", "web", PAGE, r"flex max-w-([\d.]+) flex-col", step),
    ("EMPTY_PAGE_PULL", "How much nearer to the words its buttons are than what else follows.", "web", NOTICE, r"\"-mt-([\d.]+) flex", step),
    ("EMPTY_PAGE_WIDE", "The widest its ghost and its tiles grow.", "web", PAGE, r"narrow && \"max-w-([\d.]+)", step),
    ("EMPTY_TILE_APART", "Between two tiles.", "web", PAGE, r"grid gap-([\d.]+)", step),
    ("EMPTY_TILE_PAD", "The room in a tile.", "web", PAGE, r"surface-card-settings p-([\d.]+)", step),
    ("EMPTY_TILE_GAP", "Between the title of a tile and its words.", "web", PAGE, r"min-w-0 flex-col gap-([\d.]+) rounded-card", step),
    ("EMPTY_TILE_SIGN", "The sign of a tile.", "web", PAGE, r"text-body text-foreground \[&_svg\]:size-([\d.]+)", step),
    ("EMPTY_TILE_BESIDE", "Between that and its title.", "web", PAGE, r"items-center gap-([\d.]+) text-body text-foreground", step),
    ("EMPTY_GHOST_1", "How much is seen of the first row of a ghost.", "web", PAGE, r"GHOST_OPACITY = \[\"opacity-(\d+)", part),
    ("EMPTY_GHOST_2", "Of the second.", "web", PAGE, r"GHOST_OPACITY = \[\"opacity-\d+\", \"opacity-(\d+)", part),
    ("EMPTY_GHOST_3", "Of the third.", "web", PAGE, r"GHOST_OPACITY = \[(?:\"opacity-\d+\", ){2}\"opacity-(\d+)", part),
    ("EMPTY_GHOST_ROUND", "The corner of a bar of a ghost: a bare `rounded`.", "tailwind", "theme.css", r"--radius: ([\d.]+)rem", rem),
]
