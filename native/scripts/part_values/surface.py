"""A surface that changes its size: the pill above the composer."""

PILL = SIDE + "chat/ComposerActivityPill.css"

VALUES = [
    ("GROW_WIDE", "Its width glides; so does the way it comes from.", "calm", PILL, r"--pill-move: (\d+)ms", ms),
    ("GROW_HIGH", "Its height glides.", "calm", PILL, r"height ([\d.]+)s cubic-bezier", same),
    ("GROW_CORNER", "Its corner turns.", "calm", PILL, r"border-radius ([\d.]+)s ease", same),
    ("SURFACE_SEEN", "It fades in.", "calm", PILL, r"opacity (\d+)ms ease,", ms),
    ("SURFACE_GONE", "It goes.", "calm", PILL, r"transition-duration: (\d+)ms;", ms),
    ("SURFACE_LOWER", "How far below its place it comes from and goes to.", "calm", PILL, r"translateY\((\d+)px\) scale", same),
    ("SURFACE_SMALLER", "How small it is there.", "calm", PILL, r"translateY\(\d+px\) scale\(([\d.]+)\)", same),
    ("NEW", "What is new in it fades in.", "calm", PILL, r"activity-reveal (\d+)ms ease-out", ms),
    ("NEW_LOWER", "How far below its place what is new comes from.", "calm", PILL, r"@keyframes activity-reveal \{\s+from \{\s+opacity: 0;\s+transform: translateY\((\d+)px\)", same),
]

CURVES = [
    ("glide", "A surface that changes its size.", "calm", PILL, r"--pill-move: \d+ms cubic-bezier\(([^)]+)\)"),
]
