//! The answer to a question with pictures and files, in the steps the web app takes: the server
//! keeps the pictures first, then the answer names them by question.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::client::Call;
use crate::commands;
use crate::places::files::{self, File};
use crate::send::{self, Picture};

/// What goes with the answer to one question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attached {
    pub pictures: Vec<Picture>,
    /// Other files, which the server has by now.
    pub files: Vec<File>,
}

impl Attached {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pictures.is_empty() && self.files.is_empty()
    }
}

/// An answer on its way.
pub(crate) struct Answering {
    pub thread: String,
    pub request: String,
    pub answers: Map<String, Value>,
    /// By the question's id.
    pub attached: BTreeMap<String, Attached>,
    /// The command's id.
    pub id: String,
}

impl Answering {
    /// Has the server keep the pictures. None without any.
    pub fn upload(&self) -> Option<Call> {
        let all = self.attached.values().flat_map(|one| &one.pictures);
        let all: Vec<Picture> = all.cloned().collect();
        (!all.is_empty()).then(|| send::persist(&self.thread, &self.id, &all))
    }

    /// The answer itself. `stored` is what the server said to [`Self::upload`]. None when it has
    /// not kept every picture: an answer without one would say less than the person did.
    pub fn command(&self, stored: Option<&Value>) -> Option<Value> {
        let mut stored = stored
            .and_then(|stored| stored["attachments"].as_array())
            .into_iter()
            .flatten()
            .cloned();
        let mut by_question = Map::new();
        for (question, attached) in &self.attached {
            if attached.is_empty() {
                continue;
            }
            let kept: Vec<Value> = stored.by_ref().take(attached.pictures.len()).collect();
            if kept.len() < attached.pictures.len() {
                return None;
            }
            let kept = send::with_sources(kept.into(), &attached.pictures);
            by_question.insert(question.clone(), files::with(kept, &attached.files));
        }
        let (thread, request) = (&self.thread, &self.request);
        let answers = self.answers.clone();
        Some(commands::answer(
            &self.id,
            thread,
            request,
            answers,
            by_question,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;
    use crate::places::files::Upload;

    fn picture(name: &str) -> Picture {
        Picture::new(name, b"\x89PNG\r\n".to_vec()).unwrap()
    }

    fn answering() -> Answering {
        let mut file = File::new(1, "log.csv", b"a,b\n".to_vec());
        file.upload = Upload::Done("f1".into());
        let source = json!({"kind": "window"});
        let shot = Picture {
            source: Some(Arc::new(source)),
            ..picture("two.png")
        };
        let attached = [
            (
                "a",
                Attached {
                    pictures: vec![picture("one.png")],
                    files: vec![file],
                },
            ),
            ("b", Attached::default()),
            (
                "c",
                Attached {
                    pictures: vec![shot],
                    files: Vec::new(),
                },
            ),
        ];
        Answering {
            thread: "t".into(),
            request: "r".into(),
            answers: [("a".to_owned(), json!("This one"))].into_iter().collect(),
            attached: attached.map(|(id, one)| (id.to_owned(), one)).into(),
            id: "command:1".into(),
        }
    }

    fn stored(id: &str) -> Value {
        json!({"type": "image", "id": id, "name": "x.png", "mimeType": "image/png", "sizeBytes": 6})
    }

    #[test]
    fn each_question_gets_its_own_pictures_and_files() {
        let answering = answering();
        let upload = answering.upload().expect("pictures to keep");
        assert_eq!(upload.method, "assets.persistChatAttachments");
        let names: Vec<_> = { upload.payload["attachments"].as_array().unwrap().iter() }
            .map(|one| one["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["one.png", "two.png"]);

        let kept = json!({"attachments": [stored("p1"), stored("p2")]});
        let sent = answering.command(Some(&kept)).expect("an answer");
        let by_question = sent["attachmentsByQuestionId"].as_object().unwrap();
        assert_eq!(by_question.len(), 2, "a question without any is not named");
        assert_eq!(by_question["a"][0]["id"], "p1");
        assert_eq!(by_question["a"][1]["id"], "f1");
        assert_eq!(by_question["c"][0]["id"], "p2");
        assert_eq!(by_question["c"][0]["source"]["kind"], "window");
        assert_eq!(sent["answers"], json!({"a": "This one"}));
    }

    #[test]
    fn an_answer_does_not_go_without_a_picture_the_server_did_not_keep() {
        let kept = json!({"attachments": [stored("p1")]});
        assert_eq!(answering().command(Some(&kept)), None);
        assert_eq!(answering().command(None), None);
    }

    #[test]
    fn the_contract_reads_an_answer_with_files() {
        let mut answering = answering();
        answering.attached.remove("c");
        let kept = json!({"attachments": [stored("p1")]});
        let sent = answering.command(Some(&kept)).unwrap();
        let read: Command = serde_json::from_value(sent).unwrap();
        let Command::RuntimeRequestRespond(read) = read else {
            panic!("{read:?}");
        };
        let files = read.attachments_by_question_id.flatten().unwrap();
        assert_eq!(files["a"].len(), 2);
    }
}
