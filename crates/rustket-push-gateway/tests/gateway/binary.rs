//! The binary: `--check`, and a start, one request and a clean stop (test 9).

use std::path::Path;
use std::process::Command;

use crate::support::*;

const BIN: &str = env!("CARGO_BIN_EXE_rustket-push-gateway");

fn write_config(dir: &Path, upstream: &str, with_fcm: bool) -> std::path::PathBuf {
    let mut text = format!(
        "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\nupstream = \"{upstream}\"\n"
    );
    if with_fcm {
        let sa = dir.join("sa.json");
        std::fs::write(&sa, service_account_json(PROJECT)).expect("sa");
        text.push_str(&format!(
            "[fcm]\nservice_account = {}\n",
            serde_json::json!(sa.to_str().expect("utf8"))
        ));
    }
    let p = dir.join("gateway.toml");
    std::fs::write(&p, text).expect("config");
    p
}

#[test]
fn check_accepts_a_good_file_and_refuses_a_bad_one() {
    let dir = temp_dir();
    let good = write_config(&dir, "http://127.0.0.1:9", true);
    let out = Command::new(BIN)
        .arg("--check")
        .arg(&good)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");

    let bad = dir.join("bad.toml");
    std::fs::write(
        &bad,
        format!("listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\nupstraem = \"x\"\n"),
    )
    .expect("bad");
    let out = Command::new(BIN)
        .arg("--check")
        .arg(&bad)
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unknown key `upstraem`"), "{err}");
    assert!(!err.contains(SECRET));

    let bad_key = dir.join("sa-bad.json");
    std::fs::write(&bad_key, r#"{"client_email":"a@b","private_key_id":"k","project_id":"abcd","private_key":"KEYMARKER"}"#)
        .expect("bad key");
    let cfg = dir.join("bad-key.toml");
    std::fs::write(
        &cfg,
        format!(
            "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\n",
            serde_json::json!(bad_key.to_str().expect("utf8"))
        ),
    )
    .expect("cfg");
    let out = Command::new(BIN)
        .arg("--check")
        .arg(&cfg)
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("private_key") && !err.contains("KEYMARKER"),
        "{err}"
    );

    let out = Command::new(BIN).output().expect("run");
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn starts_serves_and_stops_on_a_signal() {
    use std::io::BufRead;
    use std::process::Stdio;
    use std::time::Duration;

    for signal in ["-TERM", "-INT"] {
        let up = Fake::start(|_| Action::status(200)).await;
        let dir = temp_dir();
        let cfg = write_config(&dir, &up.url(), false);
        let mut child = Command::new(BIN)
            .arg(&cfg)
            .env("RUSTKET_PUSH_GATEWAY_LOG", "debug")
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut log = Vec::new();
        let addr = loop {
            let line = rx.recv_timeout(WAIT).expect("a log line");
            log.push(line.clone());
            if line.contains("listening")
                && let Some(a) = line.split("listen=").nth(1)
            {
                break a
                    .split_whitespace()
                    .next()
                    .expect("addr")
                    .parse()
                    .expect("addr");
            }
        };
        assert_eq!(raw(addr, b"GET /healthz HTTP/1.1\r\n\r\n").await.0, 200);
        let (s, _) = post_raw(
            addr,
            &push_path("gcm"),
            Some(b"Bearer "),
            &fixture("dm.gcm.json"),
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(up.count(), 1);
        let killed = Command::new("kill")
            .arg(signal)
            .arg(child.id().to_string())
            .status()
            .expect("kill");
        assert!(killed.success());
        let deadline = std::time::Instant::now() + WAIT;
        let status = loop {
            if let Some(s) = child.try_wait().expect("wait") {
                break s;
            }
            assert!(std::time::Instant::now() < deadline, "did not stop");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(status.success(), "{signal}: {status:?}");
        while let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
            log.push(l);
        }
        let all = log.join("\n");
        assert!(all.contains("upstream_host=127.0.0.1"), "{all}");
        assert!(all.contains("Firebase not configured"), "{all}");
        assert!(all.contains("stopped"), "{all}");
        assert!(
            !all.contains(SECRET) && !all.contains("fake-gcm-token"),
            "{all}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
