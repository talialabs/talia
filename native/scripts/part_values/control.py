"""What every control has: how much of the words' colour is mixed into its fill under the pointer and held
down, the ring of the keyboard, and how much is seen of one that is switched off."""

VALUES = [
    ("USUAL", "A transition that names no time of its own.", "tailwind", "theme.css", r"--default-transition-duration: (\d+)ms", ms),
    ("HOVER", "A control under the pointer.", "calm", CSS, r"--duration-hover: (\d+)ms", ms),
    ("FILL_HOVER", "Under the pointer.", "calm", CSS, r"--fill-hover: color-mix\(in srgb, var\(--foreground\) (\d+)%", part),
    ("FILL_ACTIVE", "Held down.", "calm", CSS, r"--fill-active: color-mix\(in srgb, var\(--foreground\) (\d+)%", part),
    ("FILL_HOVER_DARK", "Under the pointer, in a dark window.", "calm", CSS, r"@variant dark \{[^}]*--fill-hover: color-mix\(in srgb, var\(--foreground\) (\d+)%", part),
    ("FILL_ACTIVE_DARK", "Held down, in a dark window.", "calm", CSS, r"@variant dark \{[^}]*--fill-active: color-mix\(in srgb, var\(--foreground\) (\d+)%", part),
    ("RING", "The ring around what the keyboard is at: how wide.", "calm", UI + "switch.tsx", r"focus-visible:ring-(\d+) ", same),
    ("FOCUS_INK", "How much of the words' colour that ring has.", "calm", CSS, r"--focus-ring: color-mix\(in srgb, var\(--foreground\) (\d+)%", part),
    ("DIMMED", "A control that is switched off.", "calm", UI + "switch.tsx", r"data-disabled:opacity-(\d+)", part),
]
