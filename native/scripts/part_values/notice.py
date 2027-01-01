"""A message over the window, and the offer to undo."""

VALUES = [
    ("SLIDE", "A message over the window comes and goes.", "web", UI + "toast.tsx", r"transform_(\.\d+)s_cubic-bezier", same),
    ("OFFER", "The offer to undo fades in and out.", "web", SIDE + "sidebar/SidebarThreadUndoNotice.tsx", r"transition-opacity duration-(\d+) ease-out", ms),
]

CURVES = [
    ("slide", "A message over the window.", "web", UI + "toast.tsx", r"transform_\.5s_cubic-bezier\(([^)]+)\)"),
]
