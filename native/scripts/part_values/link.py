"""Words alone that are pressed."""

VALUES = [
    ("LINK_GAP", "Between the icon and the words.", "calm", UI + "button.tsx", r"cursor-pointer items-center gap-([\d.]+) font-medium underline-offset", step),
    ("LINK_UNDER", "The line under the words, from what the letters stand on.", "calm", UI + "button.tsx", r"items-center gap-[\d.]+ font-medium underline-offset-(\d+)", float),
    ("LINK_RED", "The red words of one that destroys, until the pointer is there.", "calm", UI + "button.tsx", r"\"text-destructive/(\d+) hover:text-destructive\"", part),
    ("LINK_PICKER_GAP", "Between the words and the icon of one that opens a list to choose from.", "calm", UI + "button.tsx", r"picker:\s+\"gap-(\d+)", step),
    ("LINK_PICKER_UNDER", "The line under its words.", "calm", UI + "button.tsx", r"decoration-from-font underline-offset-(\d+)", float),
]
