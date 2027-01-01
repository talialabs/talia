"""The steps of a window that has several: a circle with a number, and the name of the step."""

WIZARD = UI + "wizard.tsx"

VALUES = [
    ("STEPS_APART", "Between two of them.", "web", WIZARD, r"<ol className=\"flex shrink-0 items-center gap-([\d.]+)", step),
    ("STEP_HIGH", "One of them.", "web", WIZARD, r"\"flex h-([\d.]+) items-center gap-[\d.]+ rounded-full", step),
    ("STEP_GAP", "Between its circle and its name.", "web", WIZARD, r"\"flex h-[\d.]+ items-center gap-([\d.]+) rounded-full", step),
    ("STEP_BEFORE", "Before its circle, without its line.", "web", WIZARD, r"border-transparent ps-([\d.]+)", step),
    ("STEP_AFTER", "After its name, without its line.", "web", WIZARD, r"border-transparent ps-[\d.]+ pe-([\d.]+)", step),
    ("STEP_SIGN", "The circle.", "web", WIZARD, r"\"grid size-([\d.]+) shrink-0", step),
    ("STEP_TICK", "The tick in the circle of one that is done.", "web", WIZARD, r"<CheckIcon className=\"size-([\d.]+)", step),
    ("STEP_DONE", "How much of its colour the circle of one that is done has.", "web", WIZARD, r"bg-success/(\d+)", part),
    ("STEP_NOW", "The same of the present one.", "web", WIZARD, r"bg-info/(\d+)", part),
    ("STEP_LATER", "How much of the words' colour the circle of a later one has.", "web", WIZARD, r"bg-foreground/(\d+)", part),
]
