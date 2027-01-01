"""A few choices side by side: one of them in a track, or several as chips."""

VALUES = [
    ("SEGMENTS", "The corner of the track.", "web", UI + "toggle-group.tsx", r"\"surface-well gap-0\.5 rounded-\[(\d+)px\] p-px\"", same),
    ("SEGMENT_GAP", "Between two of them, and around them with the track's line.", "web", UI + "toggle-group.tsx", r"surface-well gap-([\d.]+) rounded-\[9px\]", step),
    ("SEGMENT_HIGH", "One of them, in a track as high as a button.", "web", UI + "toggle.tsx", r'\bsegmented:\n\s+"h-([\d.]+) ', step),
    ("SEGMENT_PAD", "Beside its words, without its line.", "web", UI + "toggle.tsx", r'\bsegmented:\n\s+"[^"]* px-([\d.]+) ', step),
    ("SEGMENT_SIGN", "How much nearer to the edge a sign stands than words.", "web", UI + "toggle.tsx", r'"\[&_svg\]:-mx-([\d.]+) relative', step),
    ("SEGMENT_TRACK", "How much of the input colour the track has.", "calm", UI + "toggle-group.tsx", r"rounded-lg bg-input/(\d+) p-0\.5", part),
    ("SEGMENT_OVER", "How much of the chosen one's ground another has under the pointer.", "calm", UI + "toggle.tsx", r"hover:bg-background/(\d+)", part),
    ("SEGMENT_OVER_DARK", "In a dark window: how much of the input colour.", "calm", UI + "toggle.tsx", r"dark:hover:bg-input/(\d+) dark:data-pressed", part),
    ("SEGMENT_ON_DARK", "The same of the chosen one.", "calm", UI + "toggle.tsx", r"dark:hover:bg-input/\d+ dark:data-pressed:bg-input/(\d+)", part),
    ("SEGMENT_DOWN", "The shadow of the chosen one, `shadow-xs`: how far down.", "tailwind", "theme.css", r"--shadow-xs: 0 (\d+)px", same),
    ("SEGMENT_SOFT", "How soft.", "tailwind", "theme.css", r"--shadow-xs: 0 \d+px (\d+)px", same),
    ("SEGMENT_INK", "And how dark.", "calm", UI + "toggle.tsx", r"data-pressed:shadow-xs/(\d+)", part),
    ("CHIP_GAP", "Between two chips.", "web", UI + "toggle-group.tsx", r'detached\s+\? cn\("gap-([\d.]+)"', step),
    ("CHIP_PAD", "Beside the words of a chip, with its line.", "web", UI + "toggle.tsx", r'\bsm: "[^"]*px-\[calc\(--spacing\(([\d.]+)\)-1px\)\]', step),
]
