use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Answer, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, Decider, DecisionRequest,
    Effort, ModelError, NormPoint, Question, QuestionKind, Usage,
};
use async_trait::async_trait;
use image::{Rgb, RgbImage};
use model_clients::chat_decider::ChatDecider;
use serde_json::{Value, json};

struct FakeChat {
    request: Mutex<Option<ChatRequest>>,
    response: ChatResponse,
}

impl FakeChat {
    fn new(value: Value) -> Self {
        Self {
            request: Mutex::new(None),
            response: ChatResponse {
                text: String::new(),
                json: Some(value),
                usage: Usage::default(),
                latency: Duration::from_millis(1),
            },
        }
    }
}

#[async_trait]
impl ChatModel for FakeChat {
    fn name(&self) -> &str {
        "fake-chat"
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        let mut captured = self
            .request
            .lock()
            .map_err(|_| ModelError::Transport("fake request lock failed".to_owned()))?;
        *captured = Some(request);
        Ok(self.response.clone())
    }
}

fn question(name: &str, kind: QuestionKind) -> Question {
    Question {
        name: name.to_owned(),
        instructions: format!("Instructions for {name}"),
        kind,
    }
}

fn decision_request(questions: Vec<Question>) -> DecisionRequest {
    DecisionRequest {
        image: Arc::new(RgbImage::from_pixel(2, 2, Rgb([20, 40, 60]))),
        state: "current state".to_owned(),
        questions,
    }
}

#[tokio::test]
async fn builds_strict_schema_and_converts_answers() {
    let fake = Arc::new(FakeChat::new(json!({
        "yes": {"yes": true, "confidence": 80},
        "pick": {"choice": "a", "confidence": 70},
        "rate": {"level": 1, "confidence": 60},
        "target": {"x": 250, "y": 750, "confidence": 90}
    })));
    let decider = ChatDecider::new(fake.clone());
    let questions = vec![
        question(
            "yes",
            QuestionKind::YesNo {
                when_true: Some("true description".to_owned()),
                when_false: Some("false description".to_owned()),
            },
        ),
        question(
            "pick",
            QuestionKind::Choice {
                options: vec![
                    ("b".to_owned(), "second".to_owned()),
                    ("a".to_owned(), "first".to_owned()),
                ],
            },
        ),
        question(
            "rate",
            QuestionKind::Score {
                levels: vec!["low".to_owned(), "high".to_owned()],
            },
        ),
        question("target", QuestionKind::Locate),
    ];
    let response = decider.decide(decision_request(questions)).await.unwrap();
    assert_eq!(
        response.answers.get("yes"),
        Some(&Answer::YesNo { probability: 0.8 })
    );
    assert_eq!(
        response.answers.get("pick"),
        Some(&Answer::Choice {
            choice: "a".to_owned(),
            confidence: 0.7,
            probabilities: BTreeMap::from([("a".to_owned(), 0.7)]),
        })
    );
    assert_eq!(
        response.answers.get("rate"),
        Some(&Answer::Score {
            score: 1.0,
            confidence: 0.6,
        })
    );
    assert_eq!(
        response.answers.get("target"),
        Some(&Answer::Locate {
            point: NormPoint::from_thousandths(250.0, 750.0),
            bbox: None,
            confidence: 0.9,
        })
    );

    let request = fake.request.lock().unwrap().take().unwrap();
    assert_eq!(request.turns.len(), 2);
    assert_eq!(request.turns[0].role, ChatRole::System);
    assert_eq!(request.turns[1].role, ChatRole::User);
    assert!(matches!(
        &request.turns[0].parts[0],
        ChatPart::Text(text) if text == "You look at one screenshot and answer every question about it. Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the element."
    ));
    assert_eq!(request.turns[1].parts.len(), 3);
    assert!(matches!(
        &request.turns[1].parts[0],
        ChatPart::Text(text) if text.contains("pick") && text.contains("target")
    ));
    assert!(matches!(
        &request.turns[1].parts[1],
        ChatPart::Text(text) if text == "current state"
    ));
    assert!(matches!(request.turns[1].parts[2], ChatPart::Image(_)));
    assert_eq!(request.effort, Effort::Low);
    assert_eq!(request.max_tokens, 2000);

    let (name, schema) = request.schema.as_ref().unwrap();
    assert_eq!(name, "decision");
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["yes", "pick", "rate", "target"]));
    assert_eq!(
        schema["properties"]["pick"]["properties"]["choice"]["enum"],
        json!(["b", "a"])
    );
    assert_eq!(
        schema["properties"]["target"]["properties"]["x"]["maximum"],
        1000
    );
    assert_eq!(schema["properties"]["yes"]["additionalProperties"], false);
}

#[tokio::test]
async fn rejects_a_choice_outside_the_options() {
    let fake = Arc::new(FakeChat::new(json!({
        "pick": {"choice": "not-an-option", "confidence": 50}
    })));
    let decider = ChatDecider::new(fake);
    let error = decider
        .decide(decision_request(vec![question(
            "pick",
            QuestionKind::Choice {
                options: vec![("a".to_owned(), "option A".to_owned())],
            },
        )]))
        .await
        .unwrap_err();
    assert!(matches!(&error, ModelError::BadResponse(_)));
    assert!(error.to_string().contains("pick"));
}

#[tokio::test]
async fn rejects_out_of_range_location_and_confidence() {
    let fake = Arc::new(FakeChat::new(json!({
        "target": {"x": 1001, "y": 20, "confidence": 50}
    })));
    let decider = ChatDecider::new(fake);
    let error = decider
        .decide(decision_request(vec![question(
            "target",
            QuestionKind::Locate,
        )]))
        .await
        .unwrap_err();
    assert!(matches!(&error, ModelError::BadResponse(_)));
    assert!(error.to_string().contains("target"));
}
