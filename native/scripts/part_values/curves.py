"""Curves that more than one part has."""

CURVES = [
    ("out", "The browser's `ease-out`, which movement written in code has.", "web", SIDE + "Sidebar.motion.ts", r'easing: "(ease-out)"'),
    ("ease", "The browser's `ease`, which a transition written by hand without a curve has.", "calm", UI + "switch.tsx", r"\[transition:(translate)_\.15s\]"),
    ("quick", "The class `ease-out`, which is another curve than the browser's.", "tailwind", "theme.css", r"--ease-out: cubic-bezier\(([^)]+)\)"),
    ("even", "The class `ease-in-out`, and a transition that names no curve.", "tailwind", "theme.css", r"--default-transition-timing-function: cubic-bezier\(([^)]+)\)"),
    ("drawer", "What is drawn in from an edge.", "web", CSS, r"--ease-drawer: cubic-bezier\(([^)]+)\)"),
]
