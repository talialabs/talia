"""A tooltip."""

less2 = lambda one: rem(one) - 2

VALUES = [
    ("TIP_WAIT", "How long the pointer rests before it opens.", "base", "tooltip/utils/constants.mjs", r"OPEN_DELAY = (\d+)", ms),
    ("TIP_AGAIN", "For this long after one closed, the next opens at once.", "base", "tooltip/provider/TooltipProvider.mjs", r"timeout = (\d+)", ms),
    ("TIP_GAP", "Between it and what it names.", "calm", UI + "tooltip.tsx", r"sideOffset = (\d+),", same),
    ("TIP_MARGIN", "How far it keeps inside the window.", "calm", UI + "tooltip.tsx", r"COLLISION_PADDING = (\d+);", same),
    ("TIP_WIDE", "The widest it grows before its words wrap.", "calm", UI + "tooltip.tsx", r"max-w-(\d+) wrap-anywhere", step),
    ("TIP_PAD_WIDE", "Beside its words.", "calm", UI + "tooltip.tsx", r"min-w-0 px-(\d+) py-", step),
    ("TIP_PAD_HIGH", "Over and under its words.", "calm", UI + "tooltip.tsx", r"min-w-0 px-\d+ py-(\d+)", step),
    ("TIP_ROUND", "Its corner: `rounded-md`, which is `--radius` less 2.", "calm", CSS, r"--radius: ([\d.]+)rem;", less2),
    ("TIP_TEXT", "The size of its words, `text-meta`.", "calm", CSS, r"--text-meta: ([\d.]+)rem;", rem),
    ("TIP_LEADING", "Its lines are this much of the size apart, `leading-snug`.", "tailwind", "theme.css", r"--leading-snug: ([\d.]+);", same),
]
