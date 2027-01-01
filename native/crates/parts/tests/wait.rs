//! Words that something loads are not seen when it is there soon.

use rune::{App, AppSpec, Cx, El, Env, Runtime, col, text};
use talia_native_parts::wait::after_a_moment;

const FRAME: f64 = 1.0 / 60.0;
const SIZE: (f32, f32) = (400.0, 300.0);

#[derive(Default)]
struct Page {
    loads: bool,
    /// The page stands at once, as another tab does.
    at_once: bool,
    there: bool,
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let inside = col()
        .key("inside")
        .children(
            page.loads
                .then(|| after_a_moment("loads", text("Loading changes..."))),
        )
        .children(page.there.then(|| text("Two files")));
    col().child(if page.at_once {
        inside.instant_changes()
    } else {
        inside
    })
}

fn opened(at_once: bool) -> Runtime<Page> {
    let spec = AppSpec::new("parts", SIZE, || unreachable!("the state is given"), view);
    let host = App::new_with(spec, move || Page {
        at_once,
        ..Page::default()
    });
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.update(|page, tx| {
        page.loads = true;
        tx.animated();
    });
    runtime
}

/// How much is seen of the words in the next so many pictures.
fn seen(runtime: &mut Runtime<Page>, pictures: usize) -> Vec<f32> {
    (0..pictures)
        .map(|_| {
            runtime.frame(FRAME);
            let all = runtime.elements().into_iter();
            all.filter(|one| one.text.as_deref() == Some("Loading changes..."))
                .map(|one| one.opacity)
                .fold(0.0, f32::max)
        })
        .collect()
}

#[test]
fn they_come_after_a_moment() {
    for at_once in [false, true] {
        let mut runtime = opened(at_once);
        let seen = seen(&mut runtime, 30);
        assert!(
            seen[..8].iter().all(|one| *one < 0.01),
            "{at_once} {seen:?}"
        );
        assert!(seen[29] > 0.99, "{at_once} {seen:?}");
    }
}

#[test]
fn they_are_never_seen_when_it_is_there_before_and_go_at_once_later() {
    for at_once in [false, true] {
        for (pictures, were_there) in [(6, false), (30, true)] {
            let mut runtime = opened(at_once);
            let before = seen(&mut runtime, pictures);
            assert_eq!(before.iter().any(|one| *one > 0.01), were_there);
            runtime.update(|page, tx| {
                (page.loads, page.there) = (false, true);
                tx.animated();
            });
            let after = seen(&mut runtime, 20);
            assert!(after.iter().all(|one| *one < 0.01), "{at_once} {after:?}");
        }
    }
}
