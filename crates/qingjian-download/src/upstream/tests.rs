use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sha2::{Digest, Sha256};

use super::catalog::ZHIYI_UPSTREAM_SPECS;
use super::parse::{FUTURE_ENGINE_FORMAT, build_upstream_model, parse_model_info};
use crate::fetch;
use crate::shared::Shared;
use crate::{DirectFile, DownloadError, Install, Item, RELEASE_TAG_FILE, Repo, Target};

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn parses_v4_upstream_metadata_and_detects_future_architecture() {
    let sha = "100abe984d6d3b417464c9a4585112cf2a222e6a";
    let model_hash = sha256_hex(b"weights");
    let tok_hash = sha256_hex(b"tok");
    let api_json = format!(
        r#"{{
  "sha": "{sha}",
  "lastModified": "2026-12-14T23:15:39.000Z",
  "siblings": [
    {{"rfilename": "model.safetensors", "size": 7, "lfs": {{"sha256": "{model_hash}", "size": 7}}}},
    {{"rfilename": "config.json", "size": 120}},
    {{"rfilename": "tokenizer.json", "size": 3, "lfs": {{"sha256": "{tok_hash}", "size": 3}}}},
    {{"rfilename": "unified_vocab.json", "size": 50}},
    {{"rfilename": "next_rows.json", "size": 80}},
    {{"rfilename": "LICENSE", "size": 10}},
    {{"rfilename": "candle_ref/src/main.rs", "size": 9999}}
  ]
}}"#
    );
    let info = parse_model_info(api_json.as_bytes()).unwrap();
    let hosts = vec![
        "https://hf-mirror.com".to_owned(),
        "https://huggingface.co".to_owned(),
    ];

    let v4_cfg = br#"{"architecture":"zhiyi-unified","name":"Zhiyi zhen-feather-1212","license":"Apache-2.0","next_word":{"light_cross_attention":"cosine"}}"#;
    let model = build_upstream_model(ZHIYI_UPSTREAM_SPECS[1], &info, Some(v4_cfg), &hosts).unwrap();
    assert_eq!(model.id, "zhiyi-feather");
    assert_eq!(model.version, "zhen-feather-1212");
    assert_eq!(model.tag, "upstream-zhiyi-feather-100abe984d6d");
    assert_eq!(model.engine_format, 4);
    assert_eq!(model.bytes, 7 + 120 + 3 + 50 + 80 + 10);
    assert_eq!(model.files.len(), 6);
    assert!(model.files.iter().all(|f| !f.name.contains("candle_ref")));
    assert_eq!(
        model.files[0].urls[0],
        format!(
            "https://hf-mirror.com/zhiyi-ime/zhiyi-zhen-feather-E25M/resolve/{sha}/model.safetensors"
        )
    );

    let future_cfg = br#"{"architecture":"zhiyi-v99-quantum","name":"Zhiyi future"}"#;
    let future =
        build_upstream_model(ZHIYI_UPSTREAM_SPECS[1], &info, Some(future_cfg), &hosts).unwrap();
    assert_eq!(future.engine_format, FUTURE_ENGINE_FORMAT);
}

/// 启动一次性本地 HTTP 测试服务：按路径返回预设状态码与字节体。
fn spawn_mock_server(
    routes: Vec<(&'static str, u16, Vec<u8>)>,
    max_requests: usize,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let handle = std::thread::spawn(move || {
        for _ in 0..max_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let (status, body) = routes
                .iter()
                .find(|(p, _, _)| *p == path)
                .map(|(_, s, b)| (*s, b.as_slice()))
                .unwrap_or((404, b"not found"));
            let reason = match status {
                200 => "OK",
                500 => "Internal Server Error",
                _ => "Not Found",
            };
            let header = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    (base, handle)
}

#[test]
fn direct_files_download_verifies_sha256_fails_over_and_replaces_atomically() {
    let root = std::env::temp_dir().join(format!(
        "qingjian-direct-download-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let downloads = root.join("downloads");

    // 预装旧版本模型
    let existing = downloads.join("models/zhiyi-mini");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("model.safetensors"), b"old-model").unwrap();
    std::fs::write(existing.join(RELEASE_TAG_FILE), "old-tag").unwrap();

    let weights = b"new-v4-weights-payload".to_vec();
    let config = b"{\"architecture\":\"zhiyi-unified\"}".to_vec();
    let weights_sha = sha256_hex(&weights);

    let (base, server) = spawn_mock_server(
        vec![
            ("/mirror1/model.safetensors", 500, b"fail".to_vec()),
            ("/mirror2/model.safetensors", 200, weights.clone()),
            ("/mirror2/config.json", 200, config.clone()),
            (
                "/bad/model.safetensors",
                200,
                b"tampered-bytes-payload".to_vec(),
            ),
        ],
        4,
    );

    // 1. 校验失败时必须拒绝安装并保留旧模型不动
    let bad_target = Target {
        item: Item::Model("zhiyi-mini".to_owned()),
        repo: Repo::Models,
        tag: "upstream-zhiyi-mini-bad".to_owned(),
        install: Install::DirectFiles {
            install_dir: "models/zhiyi-mini".to_owned(),
            files: vec![DirectFile {
                name: "model.safetensors".to_owned(),
                urls: vec![format!("{base}/bad/model.safetensors")],
                bytes: weights.len() as u64,
                sha256: Some(weights_sha.clone()),
            }],
        },
    };
    let err = fetch::run(&bad_target, &downloads, &Shared::new(None)).unwrap_err();
    assert_eq!(
        err,
        DownloadError::BadChecksum {
            name: "model.safetensors".to_owned()
        }
    );
    assert_eq!(
        std::fs::read(existing.join("model.safetensors")).unwrap(),
        b"old-model"
    );

    // 2. mirror1 返回 500 时自动切到 mirror2，后续文件优先走 mirror2，并原子替换旧目录
    let ticks = Arc::new(AtomicUsize::new(0));
    let ticks_cb = Arc::clone(&ticks);
    let good_target = Target {
        item: Item::Model("zhiyi-mini".to_owned()),
        repo: Repo::Models,
        tag: "upstream-zhiyi-mini-abc123def456".to_owned(),
        install: Install::DirectFiles {
            install_dir: "models/zhiyi-mini".to_owned(),
            files: vec![
                DirectFile {
                    name: "model.safetensors".to_owned(),
                    urls: vec![
                        format!("{base}/mirror1/model.safetensors"),
                        format!("{base}/mirror2/model.safetensors"),
                    ],
                    bytes: weights.len() as u64,
                    sha256: Some(weights_sha),
                },
                DirectFile {
                    name: "config.json".to_owned(),
                    urls: vec![
                        format!("{base}/mirror1/config.json"),
                        format!("{base}/mirror2/config.json"),
                    ],
                    bytes: config.len() as u64,
                    sha256: None,
                },
            ],
        },
    };
    let shared = Shared::new(Some(Arc::new(move || {
        ticks_cb.fetch_add(1, Ordering::Relaxed);
    })));
    fetch::run(&good_target, &downloads, &shared).unwrap();
    let _ = server.join();

    assert!(ticks.load(Ordering::Relaxed) >= 2);
    assert_eq!(
        std::fs::read(existing.join("model.safetensors")).unwrap(),
        weights
    );
    assert_eq!(std::fs::read(existing.join("config.json")).unwrap(), config);
    assert_eq!(
        std::fs::read_to_string(existing.join(RELEASE_TAG_FILE)).unwrap(),
        "upstream-zhiyi-mini-abc123def456"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn direct_files_rejects_unsafe_paths_and_urls() {
    let bad_file = Install::DirectFiles {
        install_dir: "models/zhiyi-mini".to_owned(),
        files: vec![DirectFile {
            name: "../escape".to_owned(),
            urls: vec!["https://huggingface.co/a/b".to_owned()],
            bytes: 10,
            sha256: None,
        }],
    };
    assert!(bad_file.check().is_err());

    let bad_url = Install::DirectFiles {
        install_dir: "models/zhiyi-mini".to_owned(),
        files: vec![DirectFile {
            name: "model.safetensors".to_owned(),
            urls: vec!["http://example.com/evil".to_owned()],
            bytes: 10,
            sha256: None,
        }],
    };
    assert!(bad_url.check().is_err());
}
