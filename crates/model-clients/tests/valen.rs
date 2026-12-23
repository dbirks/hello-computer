use std::{collections::BTreeMap, sync::Arc};

use agent_types::{
    Answer, Decider, DecisionRequest, ModelError, NormBox, NormPoint, Question, QuestionKind,
    config::{DeciderConfig, DeciderKind},
};
use image::{Rgb, RgbImage};
use model_clients::valen::{ImageStyle, ValenDecider};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

fn config(server: &MockServer, key: &str) -> DeciderConfig {
    DeciderConfig {
        kind: DeciderKind::Valen,
        base_url: format!("{}/v1", server.uri()),
        model: "valen-test".to_owned(),
        api_key: key.to_owned().into(),
        timeout_secs: 5,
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
async fn sends_all_question_kinds_and_parses_answers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "answers": {
                "yes": {"type": "noul", "noul": 0.75},
                "pick": {
                    "type": "choice",
                    "choice": "a",
                    "probabilities": {"z": 0.2, "a": 0.8}
                },
                "rate": {"type": "score", "score": 1.5, "confidence": 0.6},
                "target": {
                    "type": "bbox",
                    "bbox": [0.1, 0.2, 0.8, 0.9],
                    "point": [0.45, 0.55],
                    "confidence": 0.9
                }
            },
            "usage": {"prompt_tokens": 12, "completion_tokens": 7}
        })))
        .mount(&server)
        .await;
    let decider = ValenDecider::new(&config(&server, "test-key")).unwrap();
    let questions = vec![
        question(
            "yes",
            QuestionKind::YesNo {
                when_true: Some("it happened".to_owned()),
                when_false: None,
            },
        ),
        question(
            "pick",
            QuestionKind::Choice {
                options: vec![
                    ("z".to_owned(), "last option".to_owned()),
                    ("a".to_owned(), "first option".to_owned()),
                ],
            },
        ),
        question(
            "rate",
            QuestionKind::Score {
                levels: vec!["low".to_owned(), "middle".to_owned(), "high".to_owned()],
            },
        ),
        question("target", QuestionKind::Locate),
    ];
    let response = decider.decide(decision_request(questions)).await.unwrap();
    assert_eq!(
        response.answers.get("yes"),
        Some(&Answer::YesNo { probability: 0.75 })
    );
    assert_eq!(
        response.answers.get("pick"),
        Some(&Answer::Choice {
            choice: "a".to_owned(),
            confidence: 0.8,
            probabilities: BTreeMap::from([("a".to_owned(), 0.8), ("z".to_owned(), 0.2),]),
        })
    );
    assert_eq!(
        response.answers.get("rate"),
        Some(&Answer::Score {
            score: 1.5,
            confidence: 0.6,
        })
    );
    assert_eq!(
        response.answers.get("target"),
        Some(&Answer::Locate {
            point: NormPoint::new(0.45, 0.55),
            bbox: Some(NormBox::new(0.1, 0.2, 0.8, 0.9)),
            confidence: 0.9,
        })
    );
    assert_eq!(response.usage.prompt_tokens, 12);
    assert_eq!(response.usage.completion_tokens, 7);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body: Value = requests[0].body_json().unwrap();
    let encoded = body["assets"]["screen"]["data_base64"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!encoded.is_empty());
    assert_eq!(
        body,
        json!({
            "model": "valen-test",
            "state": "current state\nscreen",
            "assets": {"screen": {
                "type": "image", "format": "jpeg", "data_base64": encoded
            }},
            "questions": {
                "yes": {
                    "type": "noul", "instructions": "Instructions for yes",
                    "criteria": {"true": "it happened"}
                },
                "pick": {
                    "type": "choice", "instructions": "Instructions for pick",
                    "criteria": {"z": "last option", "a": "first option"}
                },
                "rate": {
                    "type": "score", "instructions": "Instructions for rate",
                    "criteria": ["low", "middle", "high"]
                },
                "target": {
                    "type": "bbox", "instructions": "Instructions for target", "image": 0
                }
            }
        })
    );
    let raw = String::from_utf8(requests[0].body.clone()).unwrap();
    assert!(raw.contains("\"criteria\":{\"z\":\"last option\",\"a\":\"first option\"}"));
}

#[tokio::test]
async fn missing_answer_names_the_question() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"answers": {}})))
        .mount(&server)
        .await;
    let decider = ValenDecider::new(&config(&server, "")).unwrap();
    let error = decider
        .decide(decision_request(vec![question(
            "needed",
            QuestionKind::YesNo {
                when_true: None,
                when_false: None,
            },
        )]))
        .await
        .unwrap_err();
    assert!(matches!(&error, ModelError::BadResponse(_)));
    assert!(error.to_string().contains("needed"));
}

#[tokio::test]
async fn rejects_coordinates_on_the_wrong_scale() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "answers": {"target": {
                "type": "bbox",
                "bbox": [0, 0, 1000, 1000],
                "point": [500, 500],
                "confidence": 0.5
            }}
        })))
        .mount(&server)
        .await;
    let decider = ValenDecider::new(&config(&server, "")).unwrap();
    let error = decider
        .decide(decision_request(vec![question(
            "target",
            QuestionKind::Locate,
        )]))
        .await
        .unwrap_err();
    assert!(matches!(&error, ModelError::BadResponse(_)));
    let message = error.to_string();
    assert!(message.contains("target"));
    assert!(message.contains("scale"));
}

#[tokio::test]
async fn error_status_does_not_disclose_credentials_or_url() {
    let server = MockServer::start().await;
    let key = "super-secret";
    let cfg = config(&server, key);
    let base_url = cfg.base_url.clone();
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(
            ResponseTemplate::new(401).set_body_string(format!("unauthorized {key} {base_url}")),
        )
        .mount(&server)
        .await;
    let decider = ValenDecider::new(&cfg).unwrap();
    let error = decider
        .decide(decision_request(vec![question(
            "yes",
            QuestionKind::YesNo {
                when_true: None,
                when_false: None,
            },
        )]))
        .await
        .unwrap_err();
    let message = error.to_string();
    assert!(!message.contains(key));
    assert!(!message.contains(&base_url));
    assert!(!message.contains(&server.uri()));
}

#[tokio::test]
async fn messages_image_style_uses_a_data_url_and_no_auth_when_unset() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "answers": {"yes": {"type": "noul", "noul": 0.5}}
        })))
        .mount(&server)
        .await;
    let decider = ValenDecider::new(&config(&server, ""))
        .unwrap()
        .with_image_style(ImageStyle::Messages);
    decider
        .decide(decision_request(vec![question(
            "yes",
            QuestionKind::YesNo {
                when_true: None,
                when_false: None,
            },
        )]))
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let body: Value = requests[0].body_json().unwrap();
    assert!(body.get("assets").is_none());
    let content = body["state"]["messages"][0]["content"].as_array().unwrap();
    assert_eq!(content[0], json!({"type": "text", "text": "current state"}));
    let url = content[1]["image_url"]["url"].as_str().unwrap();
    assert!(url.starts_with("data:image/jpeg;base64,"));
    assert!(requests[0].headers.get("authorization").is_none());
}
