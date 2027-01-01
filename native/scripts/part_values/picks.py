"""An icon, an emoji or a colour out of many, in rows."""

VALUES = [
    ("PICK_ACROSS", "How many stand in a row at the most.", "web", SIDE + "settings/ProjectIconPickerDialog.tsx", r'"grid grid-cols-(\d+) gap-', same),
    ("PICK_GAP", "Between two of them.", "web", SIDE + "settings/ProjectIconPickerDialog.tsx", r'"grid grid-cols-\d+ gap-([\d.]+)"', step),
    ("PICK_COLOR", "What of a colour can be pressed.", "web", SIDE + "settings/ProjectIconPickerDialog.tsx", r'"flex size-([\d.]+) items-center justify-center rounded-full', step),
    ("PICK_DOT", "And how large its dot is.", "web", SIDE + "settings/ProjectIconPickerDialog.tsx", r'cn\("size-([\d.]+) rounded-full"', step),
]
