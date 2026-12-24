//! The logo of each program and service, as the web app draws it (`ProviderInstanceIcon`). The
//! drawings are its own artwork, made by `assets/agents/make.mjs`.

use std::sync::OnceLock;

use rune::{Color, El, Icon, Pixels, el, icon};

use crate::look::Look;

/// A drawing of `assets/agents`, under its file's name.
macro_rules! drawing {
    ($name:ident, $file:literal) => {
        static $name: Icon = Icon::svg(
            concat!("talia-agent-", $file),
            include_str!(concat!("../../assets/agents/", $file, ".svg")),
        );
    };
}

drawing!(CLAUDE, "claude");
drawing!(OPENAI, "openai");
drawing!(ANTHROPIC, "anthropic");
drawing!(OPENROUTER, "openrouter");
drawing!(OLLAMA, "ollama");
drawing!(CURSOR, "cursor");
drawing!(FX, "fx");
drawing!(PI, "pi");
drawing!(KIRO, "kiro");
drawing!(MUSE, "muse");
drawing!(OPENCODE_LIGHT, "opencode-light");
drawing!(OPENCODE_DARK, "opencode-dark");

/// Antigravity's logo, which is a picture. It is decoded once, so that it keeps one identity.
fn antigravity() -> Option<Pixels> {
    static DECODED: OnceLock<Option<Pixels>> = OnceLock::new();
    let png = include_bytes!("../../assets/agents/antigravity.png");
    DECODED
        .get_or_init(|| crate::forge_signs::decoded(png, None))
        .clone()
}

/// The logo of `driver`, `size` points square, in the paint the web app gives it; none for one
/// without a logo of its own.
pub(super) fn of(look: &Look, driver: &str, size: f32) -> Option<El> {
    let dark = look.kit.dark;
    let painted = |drawing: &'static Icon, key, ink: Color| icon(drawing, size).color(ink).key(key);
    let own = |drawing: &'static Icon, key| icon(drawing, size).key(key);
    // A package's logo of one colour says which, for each look.
    let mono = Color::srgb(if dark { 0x00f5_f5f5 } else { 0x000f_0f0f });
    Some(match driver {
        "claudeAgent" => painted(&CLAUDE, "sign-claude", look.claude),
        "codex" => painted(&OPENAI, "sign-codex", look.muted),
        "openai" => painted(&OPENAI, "sign-openai", look.muted),
        // A server that speaks OpenAI's protocol, where its name is not at hand.
        "openaiCompatible" => painted(&OPENAI, "sign-openaiCompatible", look.muted),
        "anthropic" => painted(&ANTHROPIC, "sign-anthropic", look.muted),
        "openrouter" => painted(&OPENROUTER, "sign-openrouter", look.muted),
        "ollama" => painted(&OLLAMA, "sign-ollama", look.muted),
        "cursor" => painted(&CURSOR, "sign-cursor", mono),
        "fx" => painted(&FX, "sign-fx", mono),
        "pi" => painted(&PI, "sign-pi", mono),
        "kiro" => own(&KIRO, "sign-kiro"),
        "muse" => own(&MUSE, "sign-muse"),
        "opencode" if dark => own(&OPENCODE_DARK, "sign-opencode"),
        "opencode" => own(&OPENCODE_LIGHT, "sign-opencode"),
        "antigravity" => {
            let pixels = antigravity()?;
            el().w(size).h(size).pixels(&pixels).key("sign-antigravity")
        }
        _ => return None,
    })
}
