"""A badge."""

VALUES = [
    ("BADGE_HIGH", "A badge.", "web", UI + "badge.tsx", r"default: \"[^\"]*sm:h-([\d.]+)", step),
    ("BADGE_LOW", "A badge in a row of small words.", "web", UI + "badge.tsx", r"sm: \"[^\"]*sm:h-([\d.]+)", step),
    ("BADGE_TALL", "A badge beside a title.", "web", UI + "badge.tsx", r"lg: \"[^\"]*sm:h-([\d.]+)", step),
    ("BADGE_PAD", "Beside what a badge says, its line counted in.", "web", UI + "badge.tsx", r"default: \"[^\"]*px-\[calc\(--spacing\(([\d.]+)\)", step),
    ("BADGE_PAD_TALL", "The same of the one beside a title.", "web", UI + "badge.tsx", r"lg: \"[^\"]*px-\[calc\(--spacing\(([\d.]+)\)", step),
    ("BADGE_GAP", "Between its icon and its words.", "web", UI + "badge.tsx", r"items-center justify-center gap-([\d.]+)", step),
    ("BADGE_WIDE", "The widest a label from outside grows before it is cut.", "web", SIDE + "pullRequest/pullRequestPresentation.tsx", r"min-w-0 max-w-([\d.]+) shrink", step),
    ("PROFILE_WIDE", "The widest the name of a browser tab's profile grows before it is cut.", "web", SIDE + "preview/PreviewView.tsx", r"max-w-([\d.]+) shrink-0", step),
    ("BADGE_GROUND", "The black over the ground, of a badge that says nothing by its colour.", "web", CSS, r"--badge-neutral: #000000([0-9a-f]{2})", hex2),
    ("BADGE_GROUND_DARK", "The white over it, in a dark window.", "web", CSS, r"--badge-neutral: #ffffff([0-9a-f]{2})", hex2),
    ("BADGE_LIFT", "Of the usual words in the muted ones of a badge, which stand on grey.", "web", CSS, r"@utility surface-badge \{\s*--muted-lift: (\d+)%", part),
    ("BADGE_TINT", "Of the colour of its words, behind them.", "web", UI + "badge.tsx", r"tone: \"bg-\[color-mix\(in_srgb,var\(--badge-tone\)_([\d.]+)%", part),
    ("BADGE_TINT_DARK", "The same, in a dark window.", "web", UI + "badge.tsx", r"dark:bg-\[color-mix\(in_srgb,var\(--badge-tone\)_([\d.]+)%", part),
    ("LABEL_TINT", "Of the colour somebody gave a label, behind its words.", "web", UI + "badge.tsx", r"\"bg-\[color-mix\(in_srgb,var\(--label\)_([\d.]+)%", part),
    ("LABEL_TINT_DARK", "The same, in a dark window.", "web", UI + "badge.tsx", r"dark:bg-\[color-mix\(in_srgb,var\(--label\)_([\d.]+)%", part),
    ("LABEL_INK", "Of that colour in the label's words, which are else the usual ones.", "web", UI + "badge.tsx", r" text-\[color-mix\(in_srgb,var\(--label\)_([\d.]+)%", part),
    ("LABEL_INK_DARK", "The same, in a dark window.", "web", UI + "badge.tsx", r"dark:text-\[color-mix\(in_srgb,var\(--label\)_([\d.]+)%", part),
    ("BADGE_SIGN", "How much is seen of a badge's icon.", "web", UI + "badge.tsx", r"class\*='opacity-'\]\)\]:opacity-(\d+)", part),
]
