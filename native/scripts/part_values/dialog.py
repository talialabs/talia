"""A dialog, and a question."""

more8 = lambda one: rem(one) + 8

VALUES = [
    ("SCRIM", "The black over the window behind a dialog.", "web", CSS, r"--scrim: #000000([0-9a-f]{2})", hex2),
    ("SCRIM_DARK", "The same, in a dark window.", "web", CSS, r"(?s)--scrim: #000000[0-9a-f]{2}.*?--scrim: #000000([0-9a-f]{2})", hex2),
    ("DIALOG", "It comes and goes, with the ground behind it.", "calm", UI + "dialog-styles.ts", r"transition-\[scale,opacity,translate\] duration-(\d+)", ms),
    ("DIALOG_SMALLER", "How small it is before it comes, and after it went.", "calm", UI + "dialog-styles.ts", r"data-ending-style:scale-(\d+)", part),
    ("DIALOG_WIDE", "How wide a dialog is, unless its place says otherwise.", "calm", UI + "dialog.tsx", r"max-h-full max-w-(\d+)", step),
    ("QUESTION_WIDE", "How wide a question is.", "calm", UI + "alert-dialog.tsx", r"max-h-full max-w-(\d+)", step),
    ("DIALOG_ROUND", "Its corner: `rounded-2xl`, which is `--radius` and 8.", "calm", CSS, r"--radius: ([\d.]+)rem;", more8),
    ("DIALOG_MARGIN", "How far it keeps inside the window.", "calm", UI + "dialog.tsx", r"justify-items-center p-(\d+)", step),
    ("DIALOG_PAD", "The room around what is in it.", "calm", UI + "dialog.tsx", r"flex flex-col gap-[\d.]+ p-(\d+)", step),
    ("DIALOG_GAP", "Between its heading and the words under it.", "calm", UI + "dialog.tsx", r"flex flex-col gap-([\d.]+) p-", step),
    ("DIALOG_UNDER", "Under the heading, where a body comes.", "calm", UI + "dialog.tsx", r"dialog-panel\]\)\]:pb-(\d+)", step),
    ("DIALOG_OVER", "Over a body under a heading.", "calm", UI + "dialog.tsx", r"dialog-header\]\)\]:pt-(\d+)", step),
    ("DIALOG_APART", "Between the pieces of a body.", "calm", UI + "dialog.tsx", r"space-y-(\d+) p-", step),
    ("DIALOG_FADE", "A body that goes on fades out over this much of its edge.", "calm", UI + "scroll-area.tsx", r"\[--fade-size:([\d.]+)rem\]\",\n +scrollFade && scrollFadePadding", rem),
    ("DIALOG_FOOT", "Over and under the buttons in its foot.", "calm", UI + "dialog.tsx", r"border-t border-line py-(\d+)", step),
    ("DIALOG_BARE_UNDER", "Under a body whose foot has no line over it.", "calm", UI + "dialog.tsx", r"not\(\.border-t\)\)\]:pb-(\d+)", step),
    ("DIALOG_BARE_OVER", "Over the buttons of such a foot; under them is the room of the card.", "calm", UI + "dialog.tsx", r'"bare" && "pt-(\d+) pb-', step),
    ("DIALOG_FOOT_GAP", "Between those buttons.", "calm", UI + "dialog.tsx", r"flex-col-reverse gap-(\d+)", step),
    ("DIALOG_CROSS", "The cross, from the top and from the side.", "calm", UI + "dialog.tsx", r"absolute end-(\d+) top-", step),
    ("DIALOG_TITLE", "The size of its heading, `text-title`.", "calm", CSS, r"--text-title: ([\d.]+)rem;", rem),
    ("DIALOG_TITLE_LINE", "How high a line of the heading is.", "calm", CSS, r"--text-title--line-height: ([\d.]+)rem;", rem),
    ("DIALOG_WORDS", "The size of the words under it, `text-body`.", "calm", CSS, r"--text-body: ([\d.]+)rem;", rem),
    ("DIALOG_WORDS_LINE", "How high a line of those words is.", "calm", CSS, r"--text-body--line-height: ([\d.]+)rem;", rem),
    ("QUESTION_HIGH", "The words of a question scroll when they are higher than this.", "calm", UI + "alert-dialog.tsx", r"max-h-\[min\((\d+)rem,", rem),
]
