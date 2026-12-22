use rune::{AppSpec, Cx, El, col, text};
fn view(_: &(), _: &mut Cx<()>) -> El {
    col().child(text("x"))
}
fn main() {
    rune::run(AppSpec::<()> {
        ..AppSpec::new("Hello", (320.0, 200.0), || (), view)
    });
}
