use std::sync::Arc;

use agent_types::{
    Answer, Decider, DecisionRequest, ModelError, Question, QuestionKind,
    config::{DeciderConfig, DeciderKind},
};
use image::{Rgb, RgbImage};
use model_clients::valen::{ImageStyle, ValenDecider};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

/// A real response saved from the deployed valen-decision-1-5-9b server
/// (2026-12-23, four questions: noul, choice, score, bbox). No URLs or keys.
const REAL_RESPONSE: &str = include_str!("fixtures/valen-decision-1-5-9b.json");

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

/// serde_json's float parser can land one ulp away from the decimal's exact
/// value, so real-response probabilities are compared with a tolerance.
fn close(left: f64, right: f64) -> bool {
    (left - right).abs() < 1e-12
}

#[tokio::test]
async fn sends_all_question_kinds_and_parses_a_real_response() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(ResponseTemplate::new(200).set_body_string(REAL_RESPONSE))
        .mount(&server)
        .await;
    let decider = ValenDecider::new(&config(&server, "test-key")).unwrap();
    let questions = vec![
        question(
            "readable",
            QuestionKind::YesNo {
                when_true: Some("An email inbox is visible.".to_owned()),
                when_false: Some("No email inbox is visible.".to_owned()),
            },
        ),
        question(
            "action",
            QuestionKind::Choice {
                options: vec![
                    (
                        "click_compose".to_owned(),
                        "Click the Compose button".to_owned(),
                    ),
                    ("click_row".to_owned(), "Click the message row".to_owned()),
                    ("none".to_owned(), "No action opens a message".to_owned()),
                ],
            },
        ),
        question(
            "quality",
            QuestionKind::Score {
                levels: vec![
                    "unreadable".to_owned(),
                    "readable".to_owned(),
                    "very readable".to_owned(),
                ],
            },
        ),
        question("target", QuestionKind::Locate),
    ];
    let response = decider.decide(decision_request(questions)).await.unwrap();
    let Answer::YesNo { probability } = response.answers["readable"] else {
        panic!("readable must answer yes/no");
    };
    assert!(close(probability, 0.9991161504656331));
    let Answer::Choice {
        choice,
        confidence,
        probabilities,
    } = &response.answers["action"]
    else {
        panic!("action must answer with a choice");
    };
    assert_eq!(choice, "click_row");
    // The real server sends its own adjusted confidence, which differs from
    // the chosen option's probability.
    assert!(close(*confidence, 0.9814182918669572));
    assert_eq!(probabilities.len(), 3);
    assert!(close(probabilities["click_compose"], 0.001715474141251395));
    assert!(close(probabilities["click_row"], 0.9876121945779716));
    assert!(close(probabilities["none"], 0.010672331280776999));
    let Answer::Score {
        score,
        confidence: quality_confidence,
    } = response.answers["quality"]
    else {
        panic!("quality must answer with a score");
    };
    assert!(close(score, 1.9544113655288062));
    assert!(close(quality_confidence, 0.9316170482932097));
    let Answer::Locate {
        point,
        bbox,
        confidence,
    } = response.answers["target"]
    else {
        panic!("target must answer with a location");
    };
    assert!(close(point.x, 0.0847) && close(point.y, 0.211));
    let box_values = bbox.expect("a bbox question answers with a box");
    assert!(
        close(box_values.x1, 0.0097)
            && close(box_values.y1, 0.1804)
            && close(box_values.x2, 0.1597)
            && close(box_values.y2, 0.2416)
    );
    assert!(close(confidence, 0.9163));
    assert_eq!(response.usage.prompt_tokens, 1213);
    assert_eq!(response.usage.completion_tokens, 0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body: Value = requests[0].body_json().unwrap();
    // The deployed plugin forbids the hosted API's assets form.
    assert!(body.get("assets").is_none());
    let url = body["images"][0]["url"].as_str().unwrap();
    assert!(url.starts_with("data:image/jpeg;base64,"));
    assert_eq!(body["model"], json!("valen-test"));
    assert_eq!(body["state"], json!("current state"));
    assert_eq!(body["questions"]["readable"]["type"], json!("noul"));
    assert_eq!(body["questions"]["target"]["image"], json!(0));
    let raw = String::from_utf8(requests[0].body.clone()).unwrap();
    // Choice candidate order is part of the model's prompt, so it must be
    // written in input order. The Valen wire types do that explicitly, and
    // serde_json's preserve_order feature now keeps every other object in
    // written order too.
    assert!(raw.contains(
        "\"criteria\":{\"click_compose\":\"Click the Compose button\",\"click_row\":\"Click the message row\",\"none\":\"No action opens a message\"}"
    ));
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
    assert!(body.get("images").is_none());
    let content = body["state"]["messages"][0]["content"].as_array().unwrap();
    assert_eq!(content[0], json!({"type": "text", "text": "current state"}));
    let url = content[1]["image_url"]["url"].as_str().unwrap();
    assert!(url.starts_with("data:image/jpeg;base64,"));
    assert!(requests[0].headers.get("authorization").is_none());
}

#[tokio::test]
async fn rejects_oversized_images_before_sending() {
    let server = MockServer::start().await;
    // No mock is mounted: any request would fail the test.
    let decider = ValenDecider::new(&config(&server, "")).unwrap();
    // 5664 x 5664 = 32,080,896 pixels, just over the server's 32 MP limit.
    let image = RgbImage::from_pixel(5664, 5664, Rgb([10, 20, 30]));
    let error = decider
        .decide(DecisionRequest {
            image: Arc::new(image),
            state: "too big".to_owned(),
            questions: vec![question(
                "yes",
                QuestionKind::YesNo {
                    when_true: None,
                    when_false: None,
                },
            )],
        })
        .await
        .unwrap_err();
    assert!(matches!(error, ModelError::Unsupported(_)));
    assert!(error.to_string().contains("megapixels"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// Live check against the deployed Valen server. Runs only when the
/// environment names one:
///
/// ```sh
/// . scripts/env.sh
/// cargo test -p model-clients --test valen valen_live -- --ignored
/// ```
///
/// It verifies every question kind we use, the five batched questions from
/// `core-engine`'s split policy in one request, and the coordinate
/// convention: Locate answers are fractions of the original image.
#[tokio::test]
#[ignore = "requires a live Valen server; set VALEN_BASE_URL (and VALEN_API_KEY)"]
async fn valen_live() {
    let Ok(base_url) = std::env::var("VALEN_BASE_URL") else {
        eprintln!("valen_live: VALEN_BASE_URL is not set; skipping");
        return;
    };
    let model = std::env::var("VALEN_MODEL").unwrap_or_else(|_| "valen-decision-1-5-9b".to_owned());
    let config = DeciderConfig {
        kind: DeciderKind::Valen,
        base_url,
        model,
        api_key: std::env::var("VALEN_API_KEY").unwrap_or_default().into(),
        timeout_secs: 120,
    };
    let decider = ValenDecider::new(&config).unwrap();

    // Deterministic 1280x800 screenshot: white with a blue rectangle at
    // pixels [440, 320, 840, 480], the same image the Valen smoke script uses.
    let mut image = RgbImage::from_pixel(1280, 800, Rgb([255, 255, 255]));
    for y in 320..480 {
        for x in 440..840 {
            image.put_pixel(x, y, Rgb([35, 100, 220]));
        }
    }
    let image = Arc::new(image);

    let response = decider
        .decide(DecisionRequest {
            image: Arc::clone(&image),
            state: "Inspect the screenshot and identify the blue rectangle.".to_owned(),
            questions: vec![
                question(
                    "readable",
                    QuestionKind::YesNo {
                        when_true: Some("A blue rectangle is visible.".to_owned()),
                        when_false: Some("No blue rectangle is visible.".to_owned()),
                    },
                ),
                question(
                    "color",
                    QuestionKind::Choice {
                        options: vec![
                            ("blue".to_owned(), "The rectangle is blue.".to_owned()),
                            ("red".to_owned(), "The rectangle is red.".to_owned()),
                            ("none".to_owned(), "No rectangle is visible.".to_owned()),
                        ],
                    },
                ),
                question(
                    "quality",
                    QuestionKind::Score {
                        levels: vec![
                            "unreadable".to_owned(),
                            "readable".to_owned(),
                            "very readable".to_owned(),
                        ],
                    },
                ),
                Question {
                    name: "target".to_owned(),
                    instructions: "The blue rectangle.".to_owned(),
                    kind: QuestionKind::Locate,
                },
            ],
        })
        .await
        .unwrap();

    let Answer::YesNo { probability } = response.answers["readable"] else {
        panic!("readable must answer yes/no");
    };
    assert!(
        probability > 0.5,
        "the blue rectangle is obvious: {probability}"
    );
    let Answer::Choice { choice, .. } = &response.answers["color"] else {
        panic!("color must answer with a choice");
    };
    assert_eq!(choice, "blue");
    assert!(matches!(response.answers["quality"], Answer::Score { .. }));
    let Answer::Locate {
        point,
        bbox,
        confidence,
    } = response.answers["target"]
    else {
        panic!("target must answer with a location");
    };
    // Coordinates are fractions of the original image; the rectangle covers
    // x 0.34-0.66 and y 0.40-0.60, centred on (0.5, 0.5).
    let box_values = bbox.expect("a bbox question answers with a box");
    assert!(box_values.contains(point), "{box_values:?} vs {point:?}");
    assert!(
        (point.x - 0.5).abs() < 0.15 && (point.y - 0.5).abs() < 0.15,
        "point drifted from the rectangle centre: {point:?}"
    );
    assert!(
        (0.0..=1.0).contains(&confidence),
        "confidence out of range: {confidence}"
    );
    eprintln!("valen_live kinds: {:?}", response.answers);

    // The five questions core-engine's split policy batches into one request.
    let response = decider
        .decide(DecisionRequest {
            image,
            state: "Goal: Confirm the blue rectangle is visible\nWindow: Test\nLast action: none.\nWaypoint tries: 1\nActive waypoint: Verify the rectangle\nTarget hint: The blue rectangle\nExpected outcome: The rectangle is visible".to_owned(),
            questions: vec![
                question(
                    "done",
                    QuestionKind::YesNo {
                        when_true: Some("Its expected outcome is already visible.".to_owned()),
                        when_false: Some("It still needs an action.".to_owned()),
                    },
                ),
                question(
                    "blocker",
                    QuestionKind::YesNo {
                        when_true: Some("Something is covering or blocking it.".to_owned()),
                        when_false: Some("The target is visible and unobstructed.".to_owned()),
                    },
                ),
                question(
                    "next_action",
                    QuestionKind::Choice {
                        options: vec![
                            ("click".to_owned(), "left-click the located control".to_owned()),
                            ("hover".to_owned(), "hover over the located control".to_owned()),
                            ("wait".to_owned(), "wait briefly for the screen to settle".to_owned()),
                            (
                                "escalate".to_owned(),
                                "ask the planner for help".to_owned(),
                            ),
                        ],
                    },
                ),
                Question {
                    name: "where".to_owned(),
                    instructions: "Locate the target described by the active waypoint.".to_owned(),
                    kind: QuestionKind::Locate,
                },
                question(
                    "destructive",
                    QuestionKind::YesNo {
                        when_true: Some("It sends, deletes, pays for or submits something.".to_owned()),
                        when_false: Some("It is not visibly destructive.".to_owned()),
                    },
                ),
            ],
        })
        .await
        .unwrap();
    for name in ["done", "blocker", "next_action", "where", "destructive"] {
        assert!(
            response.answers.contains_key(name),
            "missing live answer for {name}"
        );
    }
    eprintln!("valen_live five: {:?}", response.answers);
}
