"""A list with a search field over it. Its rows are those of a menu."""

VALUES = [
    ("SEARCHED_HIGH", "The most such a list takes of the window.", "calm", UI + "combobox.tsx", r"max-h-\[min\(var\(--available-height\),(\d+)rem\)\]", rem),
    ("SEARCHED_SIDE", "Left and right of the field.", "calm", UI + "combobox.tsx", r"shrink-0 cursor-text px-(\d+) pt-", step),
    ("SEARCHED_OVER", "Over the field.", "calm", UI + "combobox.tsx", r"shrink-0 cursor-text px-\d+ pt-([\d.]+)", step),
    ("SEARCHED_UNDER", "Between the field and the line under it.", "calm", UI + "combobox.tsx", r"border-b border-line pb-([\d.]+)", step),
    ("SEARCHED_UP", "The field and its line stand this much higher.", "calm", UI + "combobox.tsx", r"relative -translate-y-(px) border-b", lambda one: 1.0),
    ("SEARCHED_FIELD", "How high the field is.", "calm", UI + "combobox.tsx", r"\[&_input\]:h-([\d.]+) ", step),
    ("SEARCHED_WORDS", "How far its words stand from its left end, where the sign is.", "calm", UI + "combobox.tsx", r"\[&_input\]:ps-([\d.]+) ", step),
    ("SEARCHED_SIGN", "That sign.", "calm", UI + "combobox.tsx", r"absolute top-[\d.]+ left-0 size-(\d+)", step),
    ("SEARCHED_SIGN_DOWN", "How far down it stands.", "calm", UI + "combobox.tsx", r"absolute top-([\d.]+) left-0", step),
    ("SEARCHED_SIGN_SEEN", "How much is seen of it.", "calm", UI + "combobox.tsx", r"text-muted-foreground/(\d+)\"", part),
    ("SEARCHED_TEXT", "The size of what is typed, and of the words in place of the rows.", "tailwind", "theme.css", r"--text-sm: ([\d.]+)rem;", rem),
    ("SEARCHED_NONE_LINE", "How high a line of those words is.", "tailwind", "theme.css", r"--text-sm--line-height: calc\(([\d.]+) / ", rem),
    ("SEARCHED_NONE", "Around those words.", "calm", UI + "combobox.tsx", r"not-empty:p-(\d+) text-center", step),
    ("SEARCHED_SAID_SIDE", "Beside what is said under the rows.", "calm", UI + "combobox.tsx", r"\"px-(\d+) py-\d+ font-medium", step),
    ("SEARCHED_SAID_LINE", "How high a line of it is.", "calm", CSS, r"--text-meta--line-height: ([\d.]+)rem;", rem),
    ("SEARCHED_SAID_HIGH", "Over and under it.", "calm", UI + "combobox.tsx", r"\"px-\d+ py-(\d+) font-medium", step),
]
