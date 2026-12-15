//! Answer bodies the record tests of more than one binary build.

use rocketchat::bound;
use serde_json::{Value, json};

/// `body` with a top-level `pad` of `n` bytes.
pub fn with_pad(body: &str, n: usize) -> String {
    let mut v: Value = serde_json::from_str(body).unwrap();
    v["pad"] = json!("p".repeat(n));
    v.to_string()
}

/// A `video-conference.info` body of `n` members, `me` first and then
/// `m1`..; `heavy` sets every field of a member, its strings at their
/// bounds.
pub fn call_info(n: usize, heavy: bool) -> String {
    let users: Vec<Value> = (0..n)
        .map(|i| {
            let mut u = json!({"_id": call_member_id(i), "username": format!("user{i}"),
                               "ts": "2026-11-08T00:00:00.000Z", "joined": true});
            if heavy {
                u["name"] = json!("😀".repeat(bound::MAX_LABEL));
                u["username"] = json!(format!("{i:0>255}"));
                u["avatarETag"] = json!("e".repeat(bound::MAX_TOKEN));
                for k in ["joinedAt", "declinedAt", "leftAt", "ringingAt"] {
                    u[k] = json!("2026-11-08T00:00:00.000Z");
                }
                u["declined"] = json!(false);
            }
            u
        })
        .collect();
    json!({"_id": "c1", "type": "videoconference", "rid": "R", "status": 1,
           "providerName": "jitsi", "users": users, "success": true})
    .to_string()
}

pub fn call_member_id(i: usize) -> String {
    if i == 0 {
        "me".to_owned()
    } else {
        format!("m{i}")
    }
}
