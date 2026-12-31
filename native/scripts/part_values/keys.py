"""The keys that do the same."""

VALUES = [
    ("KEY_HIGH", "A keycap, and its least width.", "calm", UI + "kbd.tsx", r"inline-flex h-(\d+) min-w-", step),
    ("KEY_PAD", "Beside what a keycap says.", "calm", UI + "kbd.tsx", r"rounded px-(\d+)", step),
    ("KEY_GAP", "Between two keycaps.", "calm", UI + "kbd.tsx", r"justify-center gap-(\d+)", step),
    ("KEY_GROUND", "How much of the words' colour a keycap's ground is.", "calm", UI + "kbd.tsx", r"bg-foreground/\[([\d.]+)\]", same),
]
