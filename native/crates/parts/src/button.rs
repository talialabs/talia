//! A button (`components/ui/button.tsx`) and an icon alone that is pressed. They are `rune-kit`'s
//! [`rune_kit::Button`] and [`rune_kit::IconButton`], dressed here once: the sizes, icons, words and
//! flat fills of refurnish, which ease as the pointer comes and goes. The ring of the keyboard is
//! that of the switch. Where the setting "Style" dresses the kit's buttons ([`Paint::styled`]) they
//! keep that ground and those colours.
//!
//! Who asks for one sets its key and what a press does, and whatever guards the place has against
//! a wrong press; and for one that opens or turns something, `expanded` or `checked` beside
//! [`Button::on`], which is only the look.
//!
//! The web's press to 0.97 is not here: refurnish took it away.

use rune::tok::TextStyle;
use rune::{Color, Direction, El, Icon, Shortcut, icon, row, text};
use rune_kit::{ButtonSkin, ButtonVariant, Spinner};

use crate::Paint;
use crate::values::{self, ButtonBox, ButtonSquare};

/// How strong the keys behind the words are against the words: the kit's own share.
const KEYS: f32 = 0.6;

/// The keys as a menu of this system writes them.
fn keycaps(keys: &str) -> String {
    let between = if cfg!(target_os = "macos") { "" } else { "+" };
    keys.parse::<Shortcut>().map_or_else(
        |_| keys.to_owned(),
        |keys| keys.menu_keycaps().join(between),
    )
}

/// What a button is for.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Variant {
    /// The one that does the thing: filled with the words' colour.
    #[default]
    Default,
    /// Another one beside it.
    Secondary,
    /// Plain, with a line around it. The app's own: refurnish fills its `outline` as
    /// [`Variant::Secondary`].
    Outline,
    /// The one that destroys: filled red.
    Destructive,
    /// As [`Variant::Secondary`], with the words of what destroys.
    DestructiveOutline,
    /// Amber words on a little amber.
    Warning,
    /// Nothing but its words until the pointer is there.
    Ghost,
    /// The same, muted until then.
    GhostMuted,
}

/// For places that still name the kit's: what destroys keeps its plain ground and red words.
impl From<ButtonVariant> for Variant {
    fn from(kit: ButtonVariant) -> Self {
        match kit {
            ButtonVariant::Contrast | ButtonVariant::Submit => Self::Default,
            ButtonVariant::Neutral | ButtonVariant::Loading => Self::Secondary,
            ButtonVariant::Warning => Self::Warning,
            ButtonVariant::Danger => Self::DestructiveOutline,
            ButtonVariant::Outline => Self::Outline,
            ButtonVariant::Ghost => Self::Ghost,
            ButtonVariant::GhostMuted | ButtonVariant::GhostFaint => Self::GhostMuted,
        }
    }
}

/// The sizes of a button with words.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Size {
    /// 20 high.
    Micro,
    /// 24 high.
    Xs,
    /// 28 high, with less room beside the words.
    Compact,
    /// 28 high, with the icon nearer to the words.
    Sm,
    /// 28 high.
    #[default]
    Default,
    /// 32 high.
    Lg,
    /// 36 high.
    Xl,
}

/// The sizes of an icon alone.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Square {
    /// 16.
    Tiny,
    /// 20.
    Micro,
    /// 24.
    Xs,
    /// 28, as high as the usual button.
    #[default]
    Sm,
    /// 32.
    Lg,
    /// 36.
    Xl,
}

impl Size {
    #[must_use]
    pub const fn bounds(self) -> ButtonBox {
        match self {
            Self::Micro => values::BUTTON_MICRO,
            Self::Xs => values::BUTTON_XS,
            Self::Compact => values::BUTTON_COMPACT,
            Self::Sm => values::BUTTON_SM,
            Self::Default => values::BUTTON_DEFAULT,
            Self::Lg => values::BUTTON_LG,
            Self::Xl => values::BUTTON_XL,
        }
    }
}

impl Square {
    #[must_use]
    pub const fn bounds(self) -> ButtonSquare {
        match self {
            Self::Tiny => values::BUTTON_ICON_TINY,
            Self::Micro => values::BUTTON_ICON_MICRO,
            Self::Xs => values::BUTTON_ICON_XS,
            Self::Sm => values::BUTTON_ICON_SM,
            Self::Lg => values::BUTTON_ICON,
            Self::Xl => values::BUTTON_ICON_LG,
        }
    }
}

/// What the two kinds share.
#[derive(Clone, Copy)]
struct Look {
    variant: Variant,
    on: bool,
    disabled: bool,
    unavailable: bool,
    busy: bool,
    loading: bool,
    turning: bool,
    /// Another size of its icon than the usual one.
    drawn: Option<f32>,
    /// Another colour of its icon than the usual one.
    inked: Option<Color>,
}

/// The colours of a button, and those under the pointer and held down.
struct Dress {
    skin: ButtonSkin,
    /// The grounds that take the place of the one at rest. The setting "Style" lays its own over it.
    grounds: Option<[Color; 2]>,
    /// The words and the icon under the pointer, where they are others.
    lit: Option<Color>,
}

impl Look {
    const fn new(variant: Variant) -> Self {
        Self {
            variant,
            on: false,
            disabled: false,
            unavailable: false,
            busy: false,
            loading: false,
            turning: false,
            drawn: None,
            inked: None,
        }
    }

    const fn takes_presses(self) -> bool {
        !(self.disabled || self.unavailable || self.at_work())
    }

    /// What a press of it began goes on.
    const fn at_work(self) -> bool {
        self.busy || self.loading
    }

    /// Neither pressed nor reached by the keyboard. Never one at work: whoever pressed it has the
    /// keyboard there, and would lose it.
    const fn passed_over(self) -> bool {
        self.disabled && !self.at_work()
    }

    /// Something turns in it.
    const fn works(self) -> bool {
        self.loading || self.turning
    }

    fn dress(self, paint: Paint) -> Dress {
        let kind = match self.variant {
            Variant::Default => ButtonVariant::Contrast,
            Variant::Secondary | Variant::DestructiveOutline | Variant::Warning => {
                ButtonVariant::Neutral
            }
            Variant::Outline => ButtonVariant::Outline,
            Variant::Destructive => ButtonVariant::Danger,
            Variant::Ghost => ButtonVariant::Ghost,
            Variant::GhostMuted => ButtonVariant::GhostMuted,
        };
        let danger = paint.kit.c.danger.fg;
        let warning = paint.kit.c.warning.fg;
        let mut skin = ButtonSkin::for_variant(paint.kit, kind);
        skin.disabled_opacity = values::DIMMED;
        if self.variant == Variant::DestructiveOutline {
            (skin.ink, skin.icon) = (danger, danger);
        } else if self.variant == Variant::Warning {
            (skin.ink, skin.icon) = (warning, warning);
        }
        if paint.styled {
            if self.on {
                skin.fill = rune_kit::over(skin.pressed, skin.fill);
                if self.variant == Variant::GhostMuted {
                    let inks = &paint.kit.c;
                    (skin.ink, skin.icon) = (inks.text_base, inks.icon_base);
                }
            }
            return Dress {
                skin,
                grounds: None,
                lit: None,
            };
        }
        let [over, held] = paint.grounds();
        let plain = Color::TRANSPARENT;
        let through = |color: Color| color.alpha(values::FILLED_HOVER);
        let [rest, over, held] = match self.variant {
            Variant::Default => [paint.words, through(paint.words), through(paint.words)],
            Variant::Destructive => [paint.red, through(paint.red), through(paint.red)],
            Variant::Secondary => [over, held, held],
            Variant::DestructiveOutline => [
                over,
                paint.red.alpha(values::RED_HOVER),
                paint.red.alpha(values::RED_ACTIVE),
            ],
            // The web's amber is a little brighter than its words, which are the only one here.
            Variant::Warning => {
                let [rest, held] = if paint.kit.dark {
                    [values::WARNING_REST_DARK, values::WARNING_HOVER_DARK]
                } else {
                    [values::WARNING_REST, values::WARNING_HOVER]
                };
                [
                    warning.alpha(rest),
                    warning.alpha(held),
                    warning.alpha(held),
                ]
            }
            Variant::Outline | Variant::Ghost | Variant::GhostMuted => [plain, over, held],
        };
        let (ink, sign) = match self.variant {
            Variant::Default => (paint.ground, paint.ground),
            Variant::Destructive => (Color::WHITE, Color::WHITE),
            Variant::Secondary => (paint.words, paint.words),
            Variant::DestructiveOutline => (danger, danger),
            Variant::Warning => (warning, warning),
            Variant::Outline | Variant::Ghost => (paint.words, paint.muted),
            Variant::GhostMuted => (paint.muted, paint.muted),
        };
        let muted = self.variant == Variant::GhostMuted;
        let (ink, sign) = if muted && self.on {
            (paint.words, paint.words)
        } else {
            (ink, sign)
        };
        skin.fill = if self.on { held } else { rest };
        (skin.hover, skin.pressed) = (plain, plain);
        (skin.ink, skin.icon, skin.sheen) = (ink, sign, None);
        skin.shadows.clear();
        skin.ring = (self.variant == Variant::Outline).then_some((1.0, paint.edge));
        Dress {
            skin,
            grounds: Some([if self.on { held } else { over }, held]),
            lit: (muted && !self.on).then_some(paint.words),
        }
    }

    /// The icon, or what turns in its place while the work goes on.
    fn sign(self, paint: Paint, glyph: &'static Icon, usual: f32, dress: &Dress) -> El {
        if self.works() {
            return self.spinner(paint, usual, dress);
        }
        let sign = icon(glyph, self.drawn.unwrap_or(usual));
        match self.inked {
            Some(color) => sign.color(color),
            None => self.tinted(sign.color(dress.skin.icon), dress),
        }
    }

    fn spinner(self, paint: Paint, usual: f32, dress: &Dress) -> El {
        let size = self.drawn.unwrap_or(usual);
        let color = self.inked.unwrap_or(dress.skin.icon);
        // As many steps a second as every other one of the app. Rune's own takes 30.
        let spinner = Spinner::new().size(size).color(color).fps(10.0);
        spinner.build(paint.kit)
    }

    /// Words or an icon, which change their colour with the ground.
    fn tinted(self, inside: El, dress: &Dress) -> El {
        match dress.lit {
            Some(color) if self.takes_presses() => inside.group_color(color),
            _ => inside,
        }
    }

    /// What the pointer, a press and the keyboard change, in the time the web app takes.
    fn finish(self, built: El, paint: Paint, dress: &Dress) -> El {
        let ease = values::even(values::HOVER);
        let built = built
            .focus_ring(values::RING, -values::RING, paint.ring())
            .hover_motion(ease, ease)
            .press_motion(ease, ease)
            .busy(self.works() || self.busy);
        if !self.takes_presses() {
            return built;
        }
        let built = match dress.grounds {
            Some([over, held]) => built.hover_fill(over).press_fill(held),
            None => built,
        };
        if dress.lit.is_some() {
            built.hover_group_pointer()
        } else {
            built
        }
    }
}

/// The settings that both kinds have.
macro_rules! shared {
    () => {
        /// The words of its tooltip. What reads the screen aloud says them after the name, unless
        /// they are the name.
        #[must_use]
        pub fn help(mut self, words: impl Into<String>) -> Self {
            self.help = Some(words.into());
            self
        }

        #[must_use]
        pub fn variant(mut self, variant: Variant) -> Self {
            self.look.variant = variant;
            self
        }

        /// The size of its icon, where the place wants another than the usual one of its size.
        #[must_use]
        pub fn icon_size(mut self, size: f32) -> Self {
            self.look.drawn = Some(size);
            self
        }

        /// The colour of its icon, where that says something: the red of a stop, or a warning. It
        /// stays so under the pointer, and is that of what turns in its place. An icon behind the
        /// words has it only where none stands before them.
        #[must_use]
        pub fn icon_color(mut self, color: Color) -> Self {
            self.look.inked = Some(color);
            self
        }

        /// What it opens is open, or what it turns is on: it looks as if held down.
        #[must_use]
        pub fn on(mut self, on: bool) -> Self {
            self.look.on = on;
            self
        }

        /// Seen dimmed, and neither pressed nor reached by the keyboard. Not for what its own press
        /// began, which is [`Self::busy`].
        #[must_use]
        pub fn disabled(mut self, disabled: bool) -> Self {
            self.look.disabled = disabled;
            self
        }

        /// Seen dimmed, but reached by the keyboard, so that one hears why. Leave what a press
        /// does off as well.
        #[must_use]
        pub fn unavailable(mut self, unavailable: bool) -> Self {
            self.look.unavailable = unavailable;
            self
        }

        /// What its own press began goes on, and its words say so: it is seen dimmed, read aloud as
        /// busy and not pressed again, and keeps the keyboard, whatever else switches it off. To be
        /// set after [`Self::disabled`], where a test of the sources looks for it.
        #[must_use]
        pub fn busy(mut self, busy: bool) -> Self {
            self.look.busy = busy;
            self
        }

        /// The same where no words say it: something turns in it, in the place of its icon or its
        /// words. It keeps its size.
        #[must_use]
        pub fn loading(mut self, loading: bool) -> Self {
            self.look.loading = loading;
            self
        }

        /// Something turns in it as in one that is at work, but a press of it still does what it
        /// says: it gives up what goes on.
        #[must_use]
        pub fn turning(mut self, turning: bool) -> Self {
            self.look.turning = turning;
            self
        }
    };
}

/// A button with words, without what a press does. Where there is no room for the words they are cut
/// short; the web app lets them run out of the button.
#[derive(Clone)]
pub struct Button {
    words: String,
    size: Size,
    before: Option<&'static Icon>,
    after: Option<&'static Icon>,
    keys: Option<&'static str>,
    keys_seen: bool,
    help: Option<String>,
    look: Look,
}

impl Button {
    #[must_use]
    pub fn new(words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            size: Size::default(),
            before: None,
            after: None,
            keys: None,
            keys_seen: false,
            help: None,
            look: Look::new(Variant::Default),
        }
    }

    shared!();

    #[must_use]
    pub fn size(self, size: Size) -> Self {
        Self { size, ..self }
    }

    /// Before the words.
    #[must_use]
    pub fn icon(self, glyph: &'static Icon) -> Self {
        Self {
            before: Some(glyph),
            ..self
        }
    }

    /// Behind the words, as the arrow of one that opens a menu.
    #[must_use]
    pub fn trailing(self, glyph: &'static Icon) -> Self {
        Self {
            after: Some(glyph),
            ..self
        }
    }

    /// The keys that do the same, as "cmd+enter": what reads the screen aloud and the tooltip say
    /// them. The place listens for them itself. One that is [`Self::unavailable`] does not say them,
    /// as they do nothing then: its help is the reason alone.
    #[must_use]
    pub fn shortcut(self, keys: &'static str) -> Self {
        Self {
            keys: Some(keys),
            ..self
        }
    }

    /// The keys of [`Button::shortcut`] are seen behind the words too, fainter.
    #[must_use]
    pub fn show_shortcut(self) -> Self {
        Self {
            keys_seen: true,
            ..self
        }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let (bounds, look, kit) = (self.size.bounds(), self.look, paint.kit);
        let dress = look.dress(paint);
        let font = TextStyle {
            size: kit.text_size(bounds.words),
            line_height: 0.0,
            ..kit.ty.ui_medium
        };
        let words = text(self.words.as_str()).font(font).truncate().min_w(0.0);
        // Without an icon there is no place for what turns: it is seen instead of the words, which
        // keep their room, so that nothing beside the button moves.
        let instead = look.works() && self.before.is_none() && self.after.is_none();
        let words = if instead {
            words.color(Color::TRANSPARENT)
        } else {
            look.tinted(words.color(dress.skin.ink), &dress)
        };
        // The kit draws the keys only behind words of its own. At work without an icon they are not
        // seen either, and keep their room.
        let words = match self.keys.filter(|_| self.keys_seen) {
            Some(keys) => {
                let ink = dress.skin.ink;
                let faint = if instead { 0.0 } else { ink.a * KEYS };
                let keys = text(keycaps(keys)).key("shortcut").font(font);
                let keys = keys.color(ink.alpha(faint)).dir(Direction::Ltr);
                row()
                    .min_w(0.0)
                    .shrink()
                    .gap(bounds.gap)
                    .child(words)
                    .child(keys)
            }
            None => words,
        };
        let pulled = |sign: El| sign.mx(-values::ICON_PULL);
        let spinner = || look.spinner(paint, bounds.icon, &dress);
        let before = { self.before }.map(|glyph| look.sign(paint, glyph, bounds.icon, &dress));
        let says_more = { self.help.as_ref() }.is_some_and(|help| *help != self.words);
        let told = self.keys.filter(|_| !look.unavailable);
        let mut button = rune_kit::Button::new(self.words)
            .disabled(look.passed_over())
            .aria_disabled(look.unavailable || look.at_work())
            .skin(dress.skin.clone())
            .label_with(move |_, _| words);
        if let Some(glyph) = self.after {
            let sign = if look.works() && before.is_none() {
                spinner()
            } else {
                let sign = icon(glyph, look.drawn.unwrap_or(bounds.icon));
                match look.inked.filter(|_| before.is_none()) {
                    Some(color) => sign.color(color),
                    None => look.tinted(sign.color(dress.skin.icon), &dress),
                }
            };
            button = button.trailing(pulled(sign));
        } else if instead {
            let edge = Some(0.0);
            let over = row().pin(edge, edge, edge, edge).center();
            button = button.trailing(over.child(spinner()));
        }
        if let Some(sign) = before {
            button = button.leading(pulled(sign));
        }
        if let Some(keys) = told {
            button = button.shortcut(keys);
        }
        if let Some(help) = self.help {
            button = button.help(help);
        }
        let built = button
            .build(kit)
            .h(bounds.high)
            .max_w_full()
            .px(bounds.pad)
            .gap(bounds.gap)
            .radius(bounds.corner);
        // The kit puts the keys into the tooltip, and they are read as keys.
        let built = if says_more {
            built
        } else if told.is_some() {
            built.description("")
        } else {
            said_by_help(built)
        };
        look.finish(built, paint, &dress)
    }
}

/// The kit gives each button a description, an empty one where it has no help, and that takes the
/// place of every `help` which is set on what is built: it is shown then and never read aloud.
/// Without one Rune reads the help itself, and not where it begins with the name or is a part of
/// it. So only for a button that was given no help of its own to say.
fn said_by_help(mut built: El) -> El {
    if let Some(more) = &mut built.cold.a11y.more {
        more.description = None;
    }
    built
}

/// An icon alone, without what a press does.
#[derive(Clone)]
pub struct IconButton {
    name: String,
    glyph: &'static Icon,
    size: Square,
    help: Option<String>,
    look: Look,
}

impl IconButton {
    /// `name` is what it does, for what reads the screen aloud, and where no `help` says more, for
    /// the pointer that rests on it: a sign alone is never left unexplained.
    #[must_use]
    pub fn new(glyph: &'static Icon, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            glyph,
            size: Square::default(),
            help: None,
            look: Look::new(Variant::Ghost),
        }
    }

    shared!();

    #[must_use]
    pub fn size(self, size: Square) -> Self {
        Self { size, ..self }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let (bounds, look) = (self.size.bounds(), self.look);
        let dress = look.dress(paint);
        let sign = look.sign(paint, self.glyph, bounds.icon, &dress);
        let says_more = { self.help.as_ref() }.is_some_and(|help| *help != self.name);
        let help = self.help.unwrap_or_else(|| self.name.clone());
        let built = rune_kit::IconButton::from_el(sign)
            .label(self.name)
            .help(help)
            .disabled(look.passed_over())
            .aria_disabled(look.unavailable || look.at_work())
            .skin(dress.skin.clone())
            .side(bounds.high)
            .build(paint.kit)
            .radius(bounds.corner);
        let built = if says_more {
            built
        } else {
            said_by_help(built)
        };
        look.finish(built, paint, &dress)
    }
}
