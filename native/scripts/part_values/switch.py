"""A switch."""

VALUES = [
    ("KNOB", "The knob of a switch.", "calm", UI + "switch.tsx", r"\[transition:translate_(\.\d+)s", same),
    ("THUMB", "A switch is this and 2 high; its knob is 2 smaller.", "calm", UI + "switch.tsx", r'sm:\[--thumb-size:--spacing\((\d+)\)\]",\n', step),
    ("THUMB_SMALL", "The same of a small switch.", "calm", UI + "switch.tsx", r'size === "sm"[^:]*\? "[^"]*sm:\[--thumb-size:--spacing\(([\d.]+)\)\]"', step),
    ("THUMB_TINY", "The same of the small one in the head of the diff.", "calm", SIDE + "DiffPanel.tsx", r"\[--thumb-size:--spacing\(([\d.]+)\)\]", step),
    ("SWITCH_EDGE", "The room around the knob of a switch.", "calm", UI + "switch.tsx", r" p-\[(\d+)px\]", same),
    ("INPUT_DARK", "How much white the track of a switch that is off has in a dark window.", "calm", CSS, r"@variant dark \{[^}]*--input: --alpha\(var\(--color-white\) / (\d+)%\)", part),
    ("MIXED", "The knob of a switch that is on for some.", "calm", UI + "switch.tsx", r"translate-x-\[calc\(\(var\(--thumb-size\)-4px\)/2\)\] opacity-(\d+)", part),
]
