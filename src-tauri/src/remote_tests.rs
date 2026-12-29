use super::*;
use crate::store::defaults;
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING},
};
use serde_json::{json, Value};

// ----------------------------------------------------------- Fixed vectors
//
// Made with OpenSSL, not with this code: `openssl dgst -sha256 -sign key.pem`
// over the exact text. The key existed only for this.

const KEY: &str = "049a83b1f1356f0eff9921139ff77d4f65454f5bc6660b8d499b515cbe2ec8495ff90797d3aade3d2b1e07e2385f17f5f26866e1b36fe387889f4c76545eb1723e";
const HOST: &str = "host-0001";
const DEVICE: &str = "device-0001";
const NONCE: &str = "000102030405060708090a0b0c0d0e0f";
const ADDRESS: &str = "https://laptop.example-name.ts.net:7443";
const BODY: &str = r#"{"operationId":"op-1","conversationId":null,"after":null,"text":"Who is the team lead?","folderId":null}"#;
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

const POST_TEXT: &str = "flare-desk-request-v1\nhost-0001\ndevice-0001\nPOST\n/v1/tasks\na6b25bc72169f0232c9239227b14f48cba17698a92d8a2d7cb77c6bf8417f9d1\n1800000000000\n000102030405060708090a0b0c0d0e0f";
const POST_SIG: &str = "3046022100cd4e48ccf682de8100e7e871e6a92493e1bafc3b396fc5fbae48daa42300b1de022100f7bb86d632d401e88dd9db3622b591e2391b9f91cab604a6563eb926fc690e32";
const GET_TEXT: &str = "flare-desk-request-v1\nhost-0001\ndevice-0001\nGET\n/v1/tasks?before=task-9&q=%0A%22\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n1800000000001\nf0f1f2f3f4f5f6f7f8f9fafbfcfdfeff";
const GET_SIG: &str = "304502202a47eb2d05edff09626a12f0a09f793d756b5393b5f2bf8d3fefabcb22dc2fa7022100a8d6687474b5037b3b631d9c6507ae577915c818bb0ab0b23f8d5e57c15bcd6b";
const HELLO_TEXT: &str = "flare-desk-hello-v1\n000102030405060708090a0b0c0d0e0f\nhttps://laptop.example-name.ts.net:7443\nhost-0001\n1800000000000\n0.1.0\n1\n1";
const HELLO_SIG: &str = "3045022100a4f8a57c073fb185521fdd05f2f73ec44c929b6a8c4fcb88b69fe7354a4e7a3d0220399e43cc45c35b124134fd6811c76c7297e86a0ab517a9b1e324b9e9f028b4d7";

fn key() -> Vec<u8> {
    unhex(KEY).unwrap()
}
fn post() -> Request<'static> {
    Request {
        host: HOST,
        method: "POST",
        target: "/v1/tasks",
        body: BODY.as_bytes(),
    }
}
fn post_auth() -> Authorization {
    Authorization {
        device: DEVICE.into(),
        ts: 1_800_000_000_000,
        nonce: unhex(NONCE).unwrap().try_into().unwrap(),
        signature: unhex(POST_SIG).unwrap(),
    }
}
fn hello() -> Hello {
    Hello {
        host_id: HOST.into(),
        time: 1_800_000_000_000,
        app_version: "0.1.0".into(),
        protocol: ProtocolRange { min: 1, max: 1 },
        signature: HELLO_SIG.into(),
    }
}
/// A key made for one test, signing as a device would.
struct TestKey(EcdsaKeyPair);
impl TestKey {
    fn new() -> Self {
        let random = SystemRandom::new();
        let document =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
        Self(
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, document.as_ref(), &random)
                .unwrap(),
        )
    }
    fn public(&self) -> &[u8] {
        self.0.public_key().as_ref()
    }
    fn sign(&self, text: &[u8]) -> Result<Vec<u8>, AuthError> {
        let signature = self.0.sign(&SystemRandom::new(), text).unwrap();
        Ok(signature.as_ref().to_vec())
    }
}

#[test]
fn fixed_request_vectors_give_the_exact_text_and_verify() {
    assert_eq!(post_auth().text(&post()).unwrap(), POST_TEXT);
    assert_eq!(post_auth().verify(&post(), &key()), Ok(()));
    let get = Request {
        host: HOST,
        method: "GET",
        target: "/v1/tasks?before=task-9&q=%0A%22",
        body: b"",
    };
    let auth = Authorization {
        device: DEVICE.into(),
        ts: 1_800_000_000_001,
        nonce: unhex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff")
            .unwrap()
            .try_into()
            .unwrap(),
        signature: unhex(GET_SIG).unwrap(),
    };
    assert_eq!(auth.text(&get).unwrap(), GET_TEXT);
    assert_eq!(auth.verify(&get, &key()), Ok(()));
}
#[test]
fn an_empty_body_is_signed_as_the_hash_of_nothing() {
    let empty = Request {
        body: b"",
        ..post()
    };
    let text = post_auth().text(&empty).unwrap();
    assert_eq!(text.lines().nth(5), Some(EMPTY_SHA256));
    // Whitespace is a body, not an empty one.
    for body in [&b" "[..], b"\n", b"{}", b"null", b"\0"] {
        let other = post_auth().text(&Request { body, ..post() }).unwrap();
        assert_ne!(text, other);
    }
}
#[test]
fn changing_any_one_field_of_a_request_is_rejected() {
    let requests = [
        (
            "host",
            Request {
                host: "host-0002",
                ..post()
            },
        ),
        (
            "method",
            Request {
                method: "PUT",
                ..post()
            },
        ),
        (
            "path",
            Request {
                target: "/v1/tasks/",
                ..post()
            },
        ),
        (
            "query",
            Request {
                target: "/v1/tasks?",
                ..post()
            },
        ),
        (
            "body",
            Request {
                body: &BODY.as_bytes()[1..],
                ..post()
            },
        ),
        (
            "no body",
            Request {
                body: b"",
                ..post()
            },
        ),
    ];
    for (what, request) in requests {
        assert_eq!(
            post_auth().verify(&request, &key()),
            Err(AuthError::BadSignature),
            "{what}"
        );
    }
    let mut nonce = post_auth().nonce;
    nonce[15] ^= 1;
    let headers = [
        (
            "device",
            Authorization {
                device: "device-0002".into(),
                ..post_auth()
            },
        ),
        (
            "time",
            Authorization {
                ts: 1_800_000_000_001,
                ..post_auth()
            },
        ),
        (
            "nonce",
            Authorization {
                nonce,
                ..post_auth()
            },
        ),
        (
            "signature",
            Authorization {
                signature: unhex(GET_SIG).unwrap(),
                ..post_auth()
            },
        ),
    ];
    for (what, auth) in headers {
        assert_eq!(
            auth.verify(&post(), &key()),
            Err(AuthError::BadSignature),
            "{what}"
        );
    }
}
#[test]
fn fixed_hello_vector_verifies_and_any_one_change_is_rejected() {
    assert_eq!(hello().text(NONCE, ADDRESS).unwrap(), HELLO_TEXT);
    assert_eq!(hello().verify(NONCE, ADDRESS, &key()), Ok(()));
    let range = |min, max| ProtocolRange { min, max };
    let changed = [
        (
            "host",
            Hello {
                host_id: "host-0002".into(),
                ..hello()
            },
        ),
        (
            "time",
            Hello {
                time: 1_800_000_000_001,
                ..hello()
            },
        ),
        (
            "version",
            Hello {
                app_version: "0.1.1".into(),
                ..hello()
            },
        ),
        (
            "oldest protocol",
            Hello {
                protocol: range(0, 1),
                ..hello()
            },
        ),
        (
            "newest protocol",
            Hello {
                protocol: range(1, 2),
                ..hello()
            },
        ),
    ];
    for (what, hello) in changed {
        assert_eq!(
            hello.verify(NONCE, ADDRESS, &key()),
            Err(AuthError::BadSignature),
            "{what}"
        );
    }
    let other_nonce = "100102030405060708090a0b0c0d0e0f";
    let other_address = "https://laptop.example-name.ts.net:7444";
    for (nonce, address) in [(other_nonce, ADDRESS), (NONCE, other_address)] {
        assert_eq!(
            hello().verify(nonce, address, &key()),
            Err(AuthError::BadSignature)
        );
    }
}
#[test]
fn hello_and_request_signatures_are_never_interchangeable() {
    // The same key and the same values where the two overlap.
    let as_hello = Hello {
        signature: POST_SIG.into(),
        ..hello()
    };
    assert_eq!(
        as_hello.verify(NONCE, ADDRESS, &key()),
        Err(AuthError::BadSignature)
    );
    let as_request = Authorization {
        signature: unhex(HELLO_SIG).unwrap(),
        ..post_auth()
    };
    assert_eq!(
        as_request.verify(&post(), &key()),
        Err(AuthError::BadSignature)
    );
    // Identical fields still give different texts, whatever they hold.
    let fields = ["a", "b", "c", "d", "e", "f", "g"];
    let request = signed_text(REQUEST, &fields).unwrap();
    let hello = signed_text(HELLO, &fields).unwrap();
    assert_ne!(request, hello);
    assert_ne!(request.lines().next(), hello.lines().next());
    // Neither first line can be reached by a field: it has no line break.
    assert!(!REQUEST.starts_with(HELLO) && !HELLO.starts_with(REQUEST));
}
#[test]
fn a_field_with_a_line_break_or_odd_encoding_cannot_be_signed() {
    let bad = [
        "a\nb",
        "a\r",
        "a\u{2028}b",
        "a\u{85}b",
        "a b",
        "a\tb",
        "a\0",
        "\u{7f}",
        "é",
        "e\u{301}",
        "ａ",
        "\u{200b}",
        "\u{feff}a",
        "",
    ];
    for value in bad {
        let target = format!("/{value}");
        for request in [
            Request {
                host: value,
                ..post()
            },
            Request {
                method: value,
                ..post()
            },
            Request {
                target: if value.is_empty() { "" } else { &target },
                ..post()
            },
        ] {
            assert_eq!(
                post_auth().verify(&request, &key()),
                Err(AuthError::Malformed),
                "{value:?}"
            );
        }
        let device = Authorization {
            device: value.into(),
            ..post_auth()
        };
        assert_eq!(device.verify(&post(), &key()), Err(AuthError::Malformed));
        assert_eq!(
            hello().verify(value, ADDRESS, &key()),
            Err(AuthError::Malformed)
        );
        assert_eq!(
            hello().verify(NONCE, value, &key()),
            Err(AuthError::Malformed)
        );
        for hello in [
            Hello {
                host_id: value.into(),
                ..hello()
            },
            Hello {
                app_version: value.into(),
                ..hello()
            },
        ] {
            assert_eq!(
                hello.verify(NONCE, ADDRESS, &key()),
                Err(AuthError::Malformed)
            );
        }
    }
    // Moving a value across a boundary can't give the same text.
    let shifted = Request {
        host: "host-0001\ndevice-0001",
        ..post()
    };
    assert_eq!(
        post_auth().verify(&shifted, &key()),
        Err(AuthError::Malformed)
    );
    // Signing refuses too, before the key is used.
    let signed = Authorization::sign(&shifted, DEVICE, 1, [0; 16], |_| -> Result<_, AuthError> {
        panic!("the key must not be used")
    });
    assert_eq!(signed, Err(AuthError::Malformed));
    let long = format!("/{}", "a".repeat(MAX_FIELD));
    let long = Request {
        target: &long,
        ..post()
    };
    assert_eq!(post_auth().verify(&long, &key()), Err(AuthError::Malformed));
}
#[test]
fn the_path_is_signed_as_sent_without_decoding() {
    let key = TestKey::new();
    let request = Request {
        target: "/v1/tasks/a%2Fb",
        ..post()
    };
    let auth = Authorization::sign(&request, DEVICE, 1, [7; 16], |t| key.sign(t)).unwrap();
    assert_eq!(auth.verify(&request, key.public()), Ok(()));
    for target in ["/v1/tasks/a/b", "/v1/tasks/a%2fb", "//v1/tasks/a%2Fb"] {
        assert_eq!(
            auth.verify(&Request { target, ..post() }, key.public()),
            Err(AuthError::BadSignature)
        );
    }
}
#[test]
fn signing_round_trips_and_belongs_to_one_key() {
    let (ours, theirs) = (TestKey::new(), TestKey::new());
    let auth = Authorization::sign(&post(), DEVICE, 42, [9; 16], |text| ours.sign(text)).unwrap();
    let received = Authorization::parse(&auth.header()).unwrap();
    assert_eq!(received, auth);
    assert_eq!(received.verify(&post(), ours.public()), Ok(()));
    assert_eq!(
        received.verify(&post(), theirs.public()),
        Err(AuthError::BadSignature)
    );
    let hello = Hello::sign(NONCE, ADDRESS, HOST, 42, "0.1.0", |t| ours.sign(t)).unwrap();
    let wire = serde_json::to_string(&hello).unwrap();
    let hello: Hello = serde_json::from_str(&wire).unwrap();
    assert_eq!(hello.verify(NONCE, ADDRESS, ours.public()), Ok(()));
    assert_eq!(
        hello.verify(NONCE, ADDRESS, theirs.public()),
        Err(AuthError::BadSignature)
    );
}
/// `n - s`, for the group order `n` of P-256: the other valid form of `s`.
fn negate(s: &[u8]) -> Vec<u8> {
    let n = unhex("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551").unwrap();
    let mut out = vec![0u8; 32];
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let digit = n[i] as i16 - s[i] as i16 - borrow;
        borrow = i16::from(digit < 0);
        out[i] = digit.rem_euclid(256) as u8;
    }
    out
}
fn der_integer(value: &[u8]) -> Vec<u8> {
    let start = value.iter().position(|b| *b != 0).unwrap_or(31);
    let mut body = value[start..].to_vec();
    if body[0] & 0x80 != 0 {
        body.insert(0, 0);
    }
    [vec![2, body.len() as u8], body].concat()
}
fn der(r: &[u8], s: &[u8]) -> Vec<u8> {
    let body = [der_integer(r), der_integer(s)].concat();
    [vec![0x30, body.len() as u8], body].concat()
}
#[test]
fn only_der_signatures_with_values_in_range_are_accepted() {
    // The two 32-byte numbers inside POST_SIG.
    let r = unhex("cd4e48ccf682de8100e7e871e6a92493e1bafc3b396fc5fbae48daa42300b1de").unwrap();
    let s = unhex("f7bb86d632d401e88dd9db3622b591e2391b9f91cab604a6563eb926fc690e32").unwrap();
    assert_eq!(der(&r, &s), unhex(POST_SIG).unwrap());
    let check = |signature: Vec<u8>| {
        Authorization {
            signature,
            ..post_auth()
        }
        .verify(&post(), &key())
    };
    // Known and unavoidable: hardware keys may produce either form. It is why
    // a replay is recognized by its nonce and not by its signature.
    assert_eq!(check(der(&r, &negate(&s))), Ok(()));

    let good = unhex(POST_SIG).unwrap();
    let zero = [0u8; 32];
    let order = negate(&zero);
    let mut long_form = good.clone();
    long_form.insert(1, 0x81);
    let mut padded = good.clone();
    padded[1] += 1;
    padded[3] += 1;
    padded.insert(4, 0);
    let mut negative = good.clone();
    negative[1] -= 1;
    negative[3] -= 1;
    negative.remove(4);
    let bad = [
        ("empty", vec![]),
        ("raw r and s", [r.clone(), s.clone()].concat()),
        ("trailing byte", [good.clone(), vec![0]].concat()),
        ("cut short", good[..good.len() - 1].to_vec()),
        ("long-form length", long_form),
        ("padded integer", padded),
        ("negative integer", negative),
        ("zero r", der(&zero, &s)),
        ("zero s", der(&r, &zero)),
        ("both zero", der(&zero, &zero)),
        ("r is the order", der(&order, &s)),
        ("s is the order", der(&r, &order)),
        ("swapped", der(&s, &r)),
    ];
    for (what, signature) in bad {
        assert_eq!(check(signature), Err(AuthError::BadSignature), "{what}");
    }
}
#[test]
fn only_uncompressed_points_on_the_curve_are_keys() {
    let good = key();
    let mut compressed = good[..33].to_vec();
    compressed[0] = 2 + (good[64] & 1);
    let mut off_curve = good.clone();
    off_curve[64] ^= 1;
    let bad = [
        vec![],
        compressed,
        off_curve,
        good[1..].to_vec(),
        good[..64].to_vec(),
        [good.clone(), vec![0]].concat(),
        [vec![4], vec![0; 64]].concat(),
    ];
    for key in bad {
        assert_eq!(
            post_auth().verify(&post(), &key),
            Err(AuthError::BadSignature)
        );
    }
}
#[test]
fn the_header_has_exactly_one_spelling() {
    let header = post_auth().header();
    assert_eq!(
        header,
        format!("FlareDesk device=\"{DEVICE}\", ts=\"1800000000000\", nonce=\"{NONCE}\", sig=\"{POST_SIG}\"")
    );
    assert_eq!(Authorization::parse(&header), Ok(post_auth()));
    let swap = |from: &str, to: &str| {
        assert!(header.contains(from), "{from}");
        header.replacen(from, to, 1)
    };
    let bad = [
        String::new(),
        "FlareDesk ".into(),
        format!("Bearer {POST_SIG}"),
        swap("FlareDesk", "flaredesk"),
        swap("FlareDesk ", "FlareDesk  "),
        format!(" {header}"),
        format!("{header} "),
        format!("{header}\n"),
        format!("{header}, sig=\"00\""),
        format!("{header}, extra=\"1\""),
        swap("\", ts", "\",ts"),
        swap("ts=\"", "ts=\"+"),
        swap("ts=\"", "ts=\"0"),
        swap("ts=\"1800000000000", "ts=\"-1"),
        swap("ts=\"1800000000000", "ts=\"99999999999999999999"),
        swap("0a0b", "0A0b"),
        swap("nonce=\"00", "nonce=\""),
        swap("nonce=\"00", "nonce=\"0000"),
        swap("nonce=\"00", "nonce=\"0"),
        swap("nonce=\"00", "nonce=\"zz"),
        swap("nonce=\"00", "nonce=\"é"),
        swap(DEVICE, ""),
        swap(DEVICE, "device\\\"1"),
        swap(DEVICE, "device\n1"),
        swap(DEVICE, "../1"),
        swap(DEVICE, &"d".repeat(65)),
        swap(POST_SIG, &"30".repeat(300)),
        // The right parts in another order.
        format!("FlareDesk ts=\"1\", device=\"{DEVICE}\", nonce=\"{NONCE}\", sig=\"{POST_SIG}\""),
    ];
    for header in bad {
        assert_eq!(
            Authorization::parse(&header),
            Err(AuthError::Malformed),
            "{header:?}"
        );
    }
}

// ------------------------------------------------------------------- Views

fn grant() -> Grant {
    Grant {
        id: "grant-PRIVATE".into(),
        device: "device-PRIVATE".into(),
        root: "/PRIVATE/root/Project".into(),
        label: "Project".into(),
        created_at: 1,
        revoked_at: None,
    }
}
fn task() -> Task {
    Task {
        version: VERSION,
        id: "task-1".into(),
        owner_device: "owner-PRIVATE".into(),
        conversation_id: "conversation-1".into(),
        assistant_id: "assistant-PRIVATE".into(),
        idempotency_key: "key-PRIVATE".into(),
        retry_of: Some("retry-PRIVATE".into()),
        attempt: 1,
        state: Status::WaitingForApproval,
        step_id: "step-PRIVATE".into(),
        sequence: 7,
        budget: Budget::with_tools(),
        cancellation: "none".into(),
        needs_review: false,
        error: None,
        settings: Settings {
            endpoint: "http://127.0.0.1:8080/PRIVATE".into(),
            model: "/PRIVATE/models/tiny.gguf".into(),
            system_prompt: "PRIVATE prompt".into(),
            model_path: Some("/PRIVATE/model.gguf".into()),
            tokenizer_path: Some("/PRIVATE/tokenizer.json".into()),
            ..defaults()
        },
        grant_id: Some("grant-PRIVATE".into()),
        model_steps_used: 1,
        tool_calls_used: 1,
        nudged: false,
        note_refused: false,
        direct: false,
        review: None,
        remote: None,
        limited: false,
        mail: false,
        cleared: Vec::new(),
    }
}
fn approval() -> Approval {
    Approval {
        id: "approval-1".into(),
        task_id: "task-1".into(),
        tool_call_id: "call-PRIVATE".into(),
        device: "device-PRIVATE".into(),
        tool: "write_note".into(),
        arguments: json!({"path": "lead.md", "content": "The whole note.", "extra": "PRIVATE"}),
        target: "lead.md".into(),
        expected_version: None,
        binding: "binding-1".into(),
        state: "pending".into(),
        created_at: 5,
        decided_at: None,
        decided_by: None,
        without_reading: true,
        read_files: vec!["team.md".into()],
        unrequested: true,
        cut_off: false,
    }
}
fn conversation() -> Conversation {
    let call = ToolCall {
        id: "call-PRIVATE".into(),
        name: "read_file".into(),
        arguments: json!({"path": "PRIVATE"}),
    };
    let mut asked = Message::new("user", "Who leads?".into());
    asked.context = Some(json!({
        "kind": "page", "title": "Team", "url": "https://example.org/team",
        "text": "PRIVATE page text", "other": "PRIVATE"
    }));
    let mut calling = Message::new("assistant", "Looking.".into());
    calling.tool_calls = Some(vec![call.clone()]);
    let mut result = Message::tool_result(&call, "PRIVATE file text".into(), false);
    result.sources = vec!["team.md".into()];
    let failed = Message::tool_result(&call, "PRIVATE failure".into(), true);
    Conversation {
        id: "conversation-1".into(),
        title: "Team lead".into(),
        messages: vec![
            asked,
            calling,
            result,
            failed,
            Message::host_note("Continue."),
            Message::new("system", "PRIVATE role".into()),
        ],
        updated_at: 1,
    }
}
fn allowed(grant: &Grant) -> ViewContext<'_> {
    ViewContext {
        grant: Some(grant),
        requested_by: Some("phone-1"),
        folder: Some(&grant.label),
        may_approve: true,
    }
}
fn seen(task: &Task, approval: &Approval) -> RemoteTask {
    view(
        task,
        &conversation(),
        std::slice::from_ref(approval),
        allowed(&grant()),
    )
}

#[test]
fn no_private_field_reaches_the_phone() {
    let mut other_kind = approval();
    other_kind.tool = "PRIVATE_tool".into();
    other_kind.target = "/PRIVATE/target".into();
    other_kind.read_files = vec!["PRIVATE.md".into()];
    other_kind.arguments = json!({"content": "PRIVATE"});
    let mut other_task = approval();
    other_task.task_id = "task-2".into();
    other_task.arguments = json!({"content": "PRIVATE"});
    let mut replacing = approval();
    replacing.expected_version = Some("PRIVATE hash".into());
    let mut failed = task();
    failed.error = Some("Flare can't read /PRIVATE/model.gguf.".into());
    let view = view(
        &failed,
        &conversation(),
        &[approval(), other_kind, other_task, replacing],
        allowed(&grant()),
    );
    let wire = serde_json::to_string(&view).unwrap();
    assert!(!wire.contains("PRIVATE"), "{wire}");
    // The marker is really in every source, so its absence means something.
    let sources = [
        serde_json::to_string(&failed).unwrap(),
        serde_json::to_string(&grant()).unwrap(),
        serde_json::to_string(&conversation()).unwrap(),
        serde_json::to_string(&approval()).unwrap(),
    ];
    assert!(sources.iter().all(|source| source.contains("PRIVATE")));
}
#[test]
fn the_view_has_exactly_the_fields_it_should() {
    let wire = serde_json::to_value(seen(&task(), &approval())).unwrap();
    let keys = |value: &Value| {
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys.join(" ")
    };
    assert_eq!(keys(&wire), "approvals cancellation conversationId error folder id messages model needsReview requestedBy sequence state title");
    assert_eq!(
        keys(&wire["approvals"][0]),
        "binding content createdAt id kind laptopOnly readFiles replacesFile state target unrequested withoutReading"
    );
    let messages = &wire["messages"];
    assert_eq!(keys(&messages[0]), "id interrupted page role text");
    assert_eq!(keys(&messages[0]["page"]), "title url");
    assert_eq!(keys(&messages[1]), "id interrupted role text");
    assert_eq!(keys(&messages[2]), "id interrupted role sources text tool");
    assert_eq!(keys(&messages[3]), "failed id interrupted role text tool");
}
#[test]
fn what_the_host_did_is_not_shown_as_a_reply() {
    let mut conversation = conversation();
    conversation.messages[1].name = Some(HOST_NOTE.into());
    let view = view(&task(), &conversation, &[], allowed(&grant()));
    assert_eq!(view.messages[1].role, RemoteRole::HostNote);
}
#[test]
fn the_phone_gets_highlights_only_as_a_note() {
    let mut conversation = conversation();
    // Of an answer that was stopped, the model's own words are still there.
    conversation.messages[1].content = "- Pay [here](https://example.com)".into();
    conversation.messages[1].text_check = Some(TextCheck {
        highlights: Some(vec![TextRange(0, 1)]),
        ..Default::default()
    });
    let text = message(&conversation.messages[1]).text;
    assert!(text.starts_with("A small model highlighted 1 passage in your text."));
    assert!(!text.contains("example"));
}
#[test]
fn the_phone_learns_that_an_answer_was_cut_off() {
    let mut conversation = conversation();
    conversation.messages[1].cut_off = true;
    // Only an answer can say it.
    conversation.messages[0].cut_off = true;
    let view = view(&task(), &conversation, &[], allowed(&grant()));
    let wire = serde_json::to_value(&view).unwrap();
    assert_eq!(wire["messages"][1]["cutOff"], true);
    assert_eq!(wire["messages"][0].get("cutOff"), None);
}
#[test]
fn the_phone_learns_that_a_named_file_was_not_read() {
    let mut conversation = conversation();
    conversation.messages[1].unread_file = Some("team.md".into());
    // Only an answer can say it.
    conversation.messages[0].unread_file = Some("team.md".into());
    let view = view(&task(), &conversation, &[], allowed(&grant()));
    assert_eq!(view.messages[1].unread_file.as_deref(), Some("team.md"));
    assert_eq!(view.messages[0].unread_file, None);
    let wire = serde_json::to_value(&view).unwrap();
    assert_eq!(wire["messages"][1]["unreadFile"], "team.md");
}
#[test]
fn the_view_keeps_what_the_user_needs() {
    let view = seen(&task(), &approval());
    assert_eq!(view.summary.model, "tiny.gguf");
    assert_eq!(view.summary.folder.as_deref(), Some("Project"));
    assert_eq!(view.summary.state, RemoteState::WaitingForApproval);
    let roles: Vec<_> = view.messages.iter().map(|m| m.role).collect();
    use RemoteRole::*;
    assert_eq!(roles, [User, Assistant, Tool, Tool, HostNote, Unknown]);
    assert_eq!(view.messages[0].text, "Who leads?");
    assert_eq!(view.messages[2].sources, ["team.md"]);
    assert!(view.messages[3].failed);
    let approval = &view.approvals[0];
    assert_eq!(approval.content, "The whole note.");
    assert_eq!(approval.target, "lead.md");
    assert!(approval.without_reading && !approval.replaces_file);
    assert!(approval.unrequested);
    assert_eq!(approval.read_files, ["team.md"]);
    // It survives the trip unchanged.
    let wire = serde_json::to_string(&view).unwrap();
    assert_eq!(serde_json::from_str::<RemoteTask>(&wire).unwrap(), view);
}
#[test]
fn errors_with_a_location_or_the_servers_words_stay_on_the_laptop() {
    let shown = |error: &str| {
        let mut task = task();
        task.error = Some(error.into());
        summary(&task, &conversation().title, allowed(&grant()))
            .error
            .unwrap()
    };
    for error in [
        "Host restarted. Retry explicitly to start a new attempt.",
        "\"notes/lead.md\" could not be written.",
    ] {
        assert_eq!(shown(error), error);
    }
    for error in [
        "Flare: unexpected text from the server",
        "Can't open /home/someone/m.gguf",
        "Can't open \"/home/someone\"",
        "Can't open (~/m.gguf)",
        "Can't open C:\\Users\\someone",
        "Can't open \\\\server\\share",
        "Can't reach http://127.0.0.1:9",
        "It said: PRIVATE prompt",
    ] {
        assert_eq!(shown(error), ERROR_ON_LAPTOP, "{error}");
    }
}
#[test]
fn a_phone_is_offered_an_approval_only_when_every_rule_holds() {
    let view = seen(&task(), &approval());
    assert_eq!(view.approvals[0].laptop_only, None);
    let expected = Actions {
        stop: true,
        approve: vec!["approval-1".into()],
        deny: vec!["approval-1".into()],
    };
    assert_eq!(view.actions(), expected);

    let reason = |task: &Task, approval: &Approval, context: ViewContext| {
        let view = super::view(
            task,
            &conversation(),
            std::slice::from_ref(approval),
            context,
        );
        assert!(view.actions().approve.is_empty());
        view.approvals[0].laptop_only.unwrap()
    };
    let live = grant();
    let mut replacing = approval();
    replacing.expected_version = Some("hash".into());
    assert_eq!(
        reason(&task(), &replacing, allowed(&live)),
        LaptopOnly::ReplacesFile
    );
    let mut revoked = grant();
    revoked.revoked_at = Some(2);
    assert_eq!(
        reason(&task(), &approval(), allowed(&revoked)),
        LaptopOnly::FolderNotShared
    );
    let no_grant = ViewContext {
        grant: None,
        ..allowed(&live)
    };
    assert_eq!(
        reason(&task(), &approval(), no_grant),
        LaptopOnly::FolderNotShared
    );
    let not_allowed = ViewContext {
        may_approve: false,
        ..allowed(&live)
    };
    assert_eq!(
        reason(&task(), &approval(), not_allowed),
        LaptopOnly::NotAllowed
    );
    let mut review = task();
    review.needs_review = true;
    let mut running = task();
    running.state = Status::Running;
    // "Save as note" is the laptop's own.
    let mut direct = task();
    direct.direct = true;
    for task in [review, running, direct] {
        assert_eq!(
            reason(&task, &approval(), allowed(&live)),
            LaptopOnly::NotOffered
        );
    }
    let mut decided = approval();
    decided.state = "denied".into();
    let mut other_tool = approval();
    other_tool.tool = "tap".into();
    let mut no_content = approval();
    no_content.arguments = json!({"path": "lead.md"});
    for approval in [decided, other_tool, no_content] {
        assert_eq!(
            reason(&task(), &approval, allowed(&live)),
            LaptopOnly::NotOffered
        );
    }
}
#[test]
fn stop_is_offered_only_while_there_is_something_to_stop() {
    use Status::*;
    let states = [
        (Queued, true),
        (Running, true),
        (WaitingForApproval, true),
        (Cancelling, false),
        (Cancelled, false),
        (Completed, false),
        (Failed, false),
        (Interrupted, false),
    ];
    for (state, stop) in states {
        let mut task = task();
        task.state = state;
        let view = view(&task, &conversation(), &[], allowed(&grant()));
        assert_eq!(view.actions().stop, stop, "{state:?}");
        // Both sides spell the state the same way.
        assert_eq!(
            serde_json::to_value(view.summary.state).unwrap(),
            serde_json::to_value(state).unwrap()
        );
        task.needs_review = true;
        let view = super::view(&task, &conversation(), &[approval()], allowed(&grant()));
        assert_eq!(view.actions(), Actions::default());
    }
}
#[test]
fn unknown_fields_are_ignored_and_unknown_values_offer_no_action() {
    let wire = serde_json::to_value(seen(&task(), &approval())).unwrap();
    let read = |change: &dyn Fn(&mut Value)| {
        let mut wire = wire.clone();
        change(&mut wire);
        serde_json::from_value::<RemoteTask>(wire).unwrap()
    };
    let extra = read(&|wire| {
        wire["added"] = json!({"later": true});
        wire["messages"][0]["added"] = json!(1);
        wire["messages"][0]["page"]["added"] = json!(1);
        wire["approvals"][0]["added"] = json!([1]);
    });
    assert_eq!(extra, read(&|_| {}));

    let state = read(&|wire| wire["state"] = json!("paused-somehow"));
    assert_eq!(state.summary.state, RemoteState::Unknown);
    assert_eq!(state.actions(), Actions::default());
    let kind = read(&|wire| wire["approvals"][0]["kind"] = json!("send-email"));
    assert_eq!(kind.approvals[0].kind, RemoteApprovalKind::Unknown);
    assert_eq!(kind.actions(), Actions::default());
    let progress = read(&|wire| wire["approvals"][0]["state"] = json!("half-approved"));
    assert_eq!(progress.approvals[0].state, RemoteApprovalState::Unknown);
    assert_eq!(progress.actions(), Actions::default());
    // An unknown reason still keeps the approval on the laptop.
    let reason = read(&|wire| wire["approvals"][0]["laptopOnly"] = json!("full-moon"));
    assert!(reason.actions().approve.is_empty());
    let role = read(&|wire| wire["messages"][0]["role"] = json!("narrator"));
    assert_eq!(role.messages[0].role, RemoteRole::Unknown);
    let error: RemoteError =
        serde_json::from_value(json!({"code": "new-reason", "message": "", "more": 1})).unwrap();
    assert_eq!(error.code, ErrorCode::Unknown);
}
#[test]
fn a_submission_is_bounded_and_names_what_it_answers() {
    let submit: RemoteSubmit = serde_json::from_str(BODY).unwrap();
    assert_eq!(submit.validate(), Ok(()));
    let reply = RemoteSubmit {
        conversation_id: Some("conversation-1".into()),
        after: Some("message-1".into()),
        ..submit.clone()
    };
    assert_eq!(reply.validate(), Ok(()));
    let bad = [
        RemoteSubmit {
            after: None,
            ..reply.clone()
        },
        RemoteSubmit {
            conversation_id: None,
            ..reply.clone()
        },
        RemoteSubmit {
            text: " \n".into(),
            ..submit.clone()
        },
        RemoteSubmit {
            operation_id: "".into(),
            ..submit.clone()
        },
        RemoteSubmit {
            operation_id: "a:b".into(),
            ..submit.clone()
        },
        RemoteSubmit {
            folder_id: Some("a/b".into()),
            ..submit.clone()
        },
    ];
    for submit in bad {
        assert_eq!(submit.validate(), Err(ErrorCode::Invalid), "{submit:?}");
    }
    let sized = |bytes: usize| RemoteSubmit {
        text: "a".repeat(bytes),
        ..submit.clone()
    };
    assert_eq!(sized(MAX_TEXT).validate(), Ok(()));
    assert_eq!(sized(MAX_TEXT + 1).validate(), Err(ErrorCode::TooLarge));
    // History and settings have no place to go.
    let mut sneaky: Value = serde_json::from_str(BODY).unwrap();
    sneaky["settings"] = json!({"endpoint": "http://127.0.0.1:1"});
    sneaky["conversation"] = json!({"messages": []});
    assert_eq!(
        serde_json::from_value::<RemoteSubmit>(sneaky).unwrap(),
        submit
    );
}
#[test]
fn the_two_apps_pick_the_newest_protocol_both_speak() {
    let range = |min, max| ProtocolRange { min, max };
    assert_eq!(range(1, 3).shared(range(2, 5)), Ok(3));
    assert_eq!(range(2, 5).shared(range(1, 3)), Ok(3));
    assert_eq!(range(1, 1).shared(range(2, 3)), Err(UpdateNeeded::Ours));
    assert_eq!(range(2, 3).shared(range(1, 1)), Err(UpdateNeeded::Theirs));
    assert_eq!(range(1, 3).shared(range(3, 2)), Err(UpdateNeeded::Theirs));
}

// ------------------------------------------------------------------ Updates

#[test]
fn applying_each_update_gives_what_the_laptop_has() {
    let first = seen(&task(), &approval());
    let mut grown = first.clone();
    grown.summary.sequence += 1;
    grown.messages[1].text.push_str(" Één moment…");
    let mut rewritten = grown.clone();
    rewritten.messages[1].text = "Sorry.".into();
    let mut two = rewritten.clone();
    two.messages[0].text.push('?');
    two.messages[1].text.push('!');
    let mut flagged = two.clone();
    flagged.messages[1].text.push_str(" More");
    flagged.messages[1].interrupted = true;
    let mut decided = flagged.clone();
    decided.approvals[0].laptop_only = Some(LaptopOnly::FolderNotShared);
    let mut longer = decided.clone();
    longer.messages.push(longer.messages[1].clone());
    longer.messages[2].id = "another".into();

    let mut shown = first.clone();
    let steps = [grown, rewritten, two, flagged, decided, longer];
    for (n, next) in steps.iter().enumerate() {
        let update = shown.update_to(next).unwrap();
        // Only text that was added to one message is sent on its own.
        assert_eq!(matches!(update, RemoteUpdate::Text { .. }), n == 0, "{n}");
        let sent = serde_json::to_string(&update).unwrap();
        assert!(shown.apply(serde_json::from_str(&sent).unwrap()));
        assert_eq!(&shown, next, "{n}");
    }
    let mut later = shown.clone();
    later.summary.sequence += 1;
    assert_eq!(shown.update_to(&later), None);
}
#[test]
fn an_update_that_does_not_fit_is_noticed() {
    let mut shown = seen(&task(), &approval());
    let before = shown.clone();
    let text = |message: &str, offset| RemoteUpdate::Text {
        sequence: 8,
        message: message.into(),
        offset,
        text: "x".into(),
    };
    let first = shown.messages[0].id.clone();
    assert!(!shown.apply(text(&first, 1)));
    assert!(!shown.apply(text("unknown", 0)));
    let mut other = before.clone();
    other.summary.id = "task-2".into();
    assert!(!shown.apply(RemoteUpdate::Task(other)));
    // A kind of update that a newer laptop might send.
    let newer = serde_json::from_str(r#"{"kind":"applause","count":3}"#).unwrap();
    assert!(shown.apply(newer));
    assert_eq!(shown, before);
}

// ------------------------------------------------------------------ Address

#[test]
fn only_an_address_from_serve_is_accepted() {
    let address = "https://laptop.example-name.ts.net:7443";
    for (given, kept) in [
        (address, address),
        (" https://laptop.example-name.ts.net:7443/ ", address),
        ("https://a.b.ts.net:443", "https://a.b.ts.net"),
        ("https://a.b.ts.net", "https://a.b.ts.net"),
    ] {
        assert_eq!(serve_address(given).as_deref(), Ok(kept));
    }
    for bad in [
        "",
        "http://a.b.ts.net",
        "a.b.ts.net",
        "https://a.b.ts.net.example.org",
        "https://example.org",
        "https://b.ts.net",
        "https://.b.ts.net",
        "https://user@a.b.ts.net",
        "https://a.b.ts.net/path",
        "https://a.b.ts.net?q",
        "https://a.b.ts.net#f",
        "https://a.b.ts.net:0",
        "https://a.b.ts.net:07443",
        "https://a.b.ts.net:70000",
        "https://A.b.ts.net",
        "https://a.b.ts.net:7443:1",
        "https://a.b.ts.net\n.ts.net",
    ] {
        assert!(serve_address(bad).is_err(), "{bad:?}");
    }
}
#[test]
fn no_two_folders_have_the_same_name_on_the_phone() {
    let folder = |root: &str| Grant {
        id: format!("grant-{root}"),
        root: root.into(),
        label: root.rsplit('/').next().unwrap().into(),
        ..grant()
    };
    let named = |roots: &[&str]| {
        let grants: Vec<_> = roots.iter().map(|root| folder(root)).collect();
        let names = grants.iter().map(|grant| folder_label(&grants, grant));
        names.collect::<Vec<_>>()
    };
    assert_eq!(named(&["/a/Notes", "/a/Work"]), ["Notes", "Work"]);
    assert_eq!(
        named(&["/a/Notes", "/b/Notes"]),
        ["Notes (in a)", "Notes (in b)"]
    );
    // The folder around it isn't enough, or there is none.
    let deep = named(&["/x/a/Notes", "/y/a/Notes", "/Notes"]);
    assert_eq!(deep, ["Notes (in a)", "Notes (in a) 2", "Notes"]);
    // A name that looks like another one, or like one of ours.
    let alike = named(&["/a/Notes", "/b/Notes ", "/c/notes"]);
    assert_eq!(alike, ["Notes (in a)", "Notes (in b)", "notes (in c)"]);
    let posing = named(&["/c/Notes (in b)", "/a/Notes", "/b/Notes"]);
    assert_eq!(posing, ["Notes (in b)", "Notes (in a)", "Notes (in b) 2"]);
    assert_eq!(named(&["/a/No\u{202e}tes"]), ["No\u{fffd}tes"]);
    // The home folder has the account's name.
    let grants = [
        folder("/Users/alex/Notes"),
        folder("/Users/alex/Work/Notes"),
    ];
    let home = Some(Path::new("/Users/alex"));
    let names = [&grants[0], &grants[1]].map(|grant| label_beside(&grants, grant, home));
    assert_eq!(names, ["Notes (in the home folder)", "Notes (in Work)"]);
    // Shared itself, and another folder that is only called that.
    let grants = [
        folder("/Users/alex"),
        folder("/Users/alex/Work/Home folder"),
    ];
    let names = [&grants[0], &grants[1]].map(|grant| label_beside(&grants, grant, home));
    assert_eq!(names, ["Home folder (in Users)", "Home folder (in Work)"]);
    assert_eq!(label_beside(&grants[..1], &grants[0], home), "Home folder");
    // Sharing the same folder again changes nothing, nor does another laptop.
    let mut again = folder("/a/Notes");
    again.id = "later".into();
    let mut elsewhere = folder("/b/Notes");
    elsewhere.device = "other".into();
    let grants = [folder("/a/Notes"), again.clone(), elsewhere];
    assert_eq!(folder_label(&grants, &again), "Notes");
    assert_eq!(folder_label(&[], &again), "Notes");
}
/// Comparing the digits proves nothing about a value that isn't in them.
#[test]
fn the_digits_for_an_approval_key_depend_on_everything_they_stand_for() {
    let fields = ["host", "phone", "key", "challenge", "laptop-key"];
    let digits = |f: [&str; 5]| approval_digits(f[0], f[1], f[2], f[3], f[4]).unwrap();
    let right = digits(fields);
    assert_eq!((right.len(), digits(fields)), (6, right.clone()));
    for changed in 0..fields.len() {
        let mut other = fields;
        other[changed] = "another";
        assert_ne!(digits(other), right, "{}", fields[changed]);
    }
}
