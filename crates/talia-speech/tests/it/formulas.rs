//! The words of formulas: upstream's own `MathSpeech.ts` under the real
//! Node.js, over a made-up KaTeX (`katex.js`) and Speech Rule Engine
//! (`sre.js`). `../upstream/formulas.json` is what upstream's code made of
//! `formula-cases.json`.

use serde_json::Value;
use talia_speech::SpeechFeature;

use crate::dictation::node;
use crate::models::call;
use crate::server::Server;

#[tokio::test]
async fn formulas_are_said_as_upstream_says_them() -> anyhow::Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../upstream/formula-cases.json"))?;
    let recorded: Vec<Value> = serde_json::from_str(include_str!("../upstream/formulas.json"))?;
    // Nothing answers there: the packages are in place already.
    let speech =
        SpeechFeature::with_providers_at("http://127.0.0.1:1".to_owned()).with_node(node());
    let server = Server::of(speech, talia_kernel::testing::env())?;
    let folder = server.home.path().join("userdata/speech/engine");
    let folder = folder.join(SpeechFeature::math_engine_folder());
    let mut mark = "made-up".to_owned();
    for (name, main, text) in [
        ("katex", "dist/katex.js", include_str!("katex.js")),
        ("speech-rule-engine", "lib/sre.js", include_str!("sre.js")),
    ] {
        let package = format!("node_modules/{name}");
        let file = format!("{package}/{main}");
        std::fs::create_dir_all(folder.join(&file).parent().unwrap_or(&folder))?;
        std::fs::write(folder.join(&file), text)?;
        std::fs::write(folder.join(package).join("package.json"), "{}")?;
        mark = format!("{mark}\n{file}");
    }
    std::fs::write(folder.join(".talia-complete"), mark)?;

    assert_eq!(cases.len(), recorded.len());
    for (case, words) in cases.iter().zip(&recorded) {
        let path = "/api/voice/synthesis/math";
        let (status, body) = call(&server, "POST", path, "full", Some(case.clone())).await?;
        assert_eq!(status, 200, "{body}");
        assert_eq!(&body["words"], words, "{}", case["language"]);
    }
    Ok(())
}
