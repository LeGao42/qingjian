//! 在线词库订阅的本地 HTTP Mock 测试：GitHub 提交检查、304 跳过、子文件增量更新、限流退回、单文件直链与周期判定。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use qingjian_dictionary::Dictionary;

use super::*;

#[derive(Clone)]
struct MockResponse {
    status: u16,
    etag: Option<String>,
    body: String,
}

struct MockServer {
    base_url: String,
    hits: Arc<Mutex<HashMap<String, usize>>>,
    routes: Arc<Mutex<HashMap<String, MockResponse>>>,
    stop: Arc<AtomicUsize>,
}

impl MockServer {
    fn start(initial: HashMap<String, MockResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock HTTP server");
        let addr = listener.local_addr().unwrap();
        let routes = Arc::new(Mutex::new(initial));
        let hits = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicUsize::new(0));
        let routes_bg = Arc::clone(&routes);
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stop_bg.load(Ordering::Relaxed) != 0 {
                    break;
                }
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_owned();
                let mut if_none_match = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0
                        || line == "\r\n"
                        || line == "\n"
                    {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("if-none-match")
                    {
                        if_none_match = Some(value.trim().to_owned());
                    }
                }
                *hits_bg.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
                let entry = routes_bg.lock().unwrap().get(&path).cloned();
                let mut stream = stream;
                let response = match entry {
                    Some(mock)
                        if mock.status == 200
                            && mock.etag.is_some()
                            && mock.etag == if_none_match =>
                    {
                        "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    }
                    Some(mock) => {
                        let reason = match mock.status {
                            200 => "OK",
                            403 => "Forbidden",
                            _ => "Error",
                        };
                        let etag_header = mock
                            .etag
                            .map(|tag| format!("ETag: {tag}\r\n"))
                            .unwrap_or_default();
                        format!(
                            "HTTP/1.1 {} {reason}\r\n{etag_header}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                            mock.status,
                            mock.body.len(),
                            mock.body
                        )
                    }
                    None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned(),
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Self {
            base_url: format!("http://{addr}"),
            hits,
            routes,
            stop,
        }
    }

    fn set(&self, path: &str, response: MockResponse) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_owned(), response);
    }

    fn hits_of(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(1, Ordering::Relaxed);
        let addr = self.base_url.trim_start_matches("http://");
        let _ = std::net::TcpStream::connect(addr);
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("qingjian-sub-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn interval_due_logic_respects_manual_and_days() {
    assert!(!SubscriptionChecker::is_due(0, 1_000_000, 0));
    assert!(SubscriptionChecker::is_due(0, 1_000_000, 7));
    let week = 7 * 24 * 60 * 60;
    assert!(!SubscriptionChecker::is_due(
        1_000_000,
        1_000_000 + week - 1,
        7
    ));
    assert!(SubscriptionChecker::is_due(1_000_000, 1_000_000 + week, 7));
    let day = 24 * 60 * 60;
    assert!(SubscriptionChecker::is_due(1_000_000, 1_000_000 + day, 1));
}

#[test]
fn github_dir_syncs_skips_304_updates_on_new_commit_and_prunes_unchecked() {
    let mut routes = HashMap::new();
    routes.insert(
        "/repos/iDvel/rime-ice/commits?path=cn_dicts&sha=main&per_page=1".to_owned(),
        MockResponse {
            status: 200,
            etag: Some("\"etag-commit-1\"".to_owned()),
            body: r#"[{"sha":"1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]"#.to_owned(),
        },
    );
    routes.insert(
        "/iDvel/rime-ice/1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/cn_dicts/base.dict.yaml"
            .to_owned(),
        MockResponse {
            status: 200,
            etag: Some("\"etag-base-1\"".to_owned()),
            body: "---\nname: base\n...\n雾凇\twu song\t500\n重\tzhong\t300\n重\tchong\t100\n"
                .to_owned(),
        },
    );
    routes.insert(
        "/iDvel/rime-ice/1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/cn_dicts/others.dict.yaml"
            .to_owned(),
        MockResponse {
            status: 200,
            etag: Some("\"etag-others-1\"".to_owned()),
            body: "---\nname: others\n...\n容错\trong cuo\t0%\n".to_owned(),
        },
    );
    let server = MockServer::start(routes);
    let endpoints = Endpoints {
        github_api: server.base_url.clone(),
        github_raw: server.base_url.clone(),
    };
    let dir = scratch("github");
    let dicts = dir.join("dicts");
    let state_path = dir.join(STATE_FILE);

    let mut sub = Subscription {
        id: "rime-ice".to_owned(),
        name: "雾凇拼音".to_owned(),
        enabled: true,
        source: Source::GithubDir {
            repo: "iDvel/rime-ice".to_owned(),
            branch: "main".to_owned(),
            path: "cn_dicts".to_owned(),
            files: vec!["base.dict.yaml".to_owned(), "others.dict.yaml".to_owned()],
        },
        license: "GPL-3.0-or-later".to_owned(),
    };

    let mut no_refs = Vec::new;
    let mut progress_count = 0usize;
    let first = {
        let mut on_progress = |_| progress_count += 1;
        sync_subscriptions(
            std::slice::from_ref(&sub),
            &dicts,
            &state_path,
            &endpoints,
            &mut no_refs,
            &mut on_progress,
        )
    };
    assert_eq!((first.checked, first.updated, first.unchanged), (1, 1, 0));
    assert!(first.failed.is_empty());
    assert!(progress_count >= 2);
    let base_dict = Dictionary::from_path(dicts.join("rime-ice-base.qj")).unwrap();
    assert_eq!(base_dict.metadata().unwrap().name, "雾凇拼音 · base");
    assert_eq!(base_dict.metadata().unwrap().version, "1111111");
    assert_eq!(base_dict.metadata().unwrap().license, "GPL-3.0-or-later");
    assert_eq!(base_dict.lookup(&["wu", "song"], false)[0].text, "雾凇");

    // 第二轮相同 ETag：API 返回 304，不重复下载任何词库文件
    let mut ignore = |_| {};
    let second = sync_subscriptions(
        std::slice::from_ref(&sub),
        &dicts,
        &state_path,
        &endpoints,
        &mut no_refs,
        &mut ignore,
    );
    assert_eq!(
        (second.checked, second.updated, second.unchanged),
        (1, 0, 1)
    );
    assert_eq!(
        server.hits_of(
            "/iDvel/rime-ice/1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/cn_dicts/base.dict.yaml"
        ),
        1
    );

    // 上游有新提交：只改 base，others ETag 未变；同时用户取消勾选 others
    server.set(
        "/repos/iDvel/rime-ice/commits?path=cn_dicts&sha=main&per_page=1",
        MockResponse {
            status: 200,
            etag: Some("\"etag-commit-2\"".to_owned()),
            body: r#"[{"sha":"2222222bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]"#.to_owned(),
        },
    );
    server.set(
        "/iDvel/rime-ice/2222222bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/cn_dicts/base.dict.yaml",
        MockResponse {
            status: 200,
            etag: Some("\"etag-base-2\"".to_owned()),
            body: "---\nname: base\n...\n新热词\txin re ci\t900\n".to_owned(),
        },
    );
    sub.source = Source::GithubDir {
        repo: "iDvel/rime-ice".to_owned(),
        branch: "main".to_owned(),
        path: "cn_dicts".to_owned(),
        files: vec!["base.dict.yaml".to_owned()],
    };
    let third = sync_subscriptions(
        std::slice::from_ref(&sub),
        &dicts,
        &state_path,
        &endpoints,
        &mut no_refs,
        &mut ignore,
    );
    assert_eq!((third.checked, third.updated, third.unchanged), (1, 1, 0));
    let updated_base = Dictionary::from_path(dicts.join("rime-ice-base.qj")).unwrap();
    assert_eq!(updated_base.metadata().unwrap().version, "2222222");
    assert_eq!(
        updated_base.lookup(&["xin", "re", "ci"], false)[0].text,
        "新热词"
    );
    assert!(!dicts.join("rime-ice-others.qj").exists());
    assert!(dicts.join("removed/rime-ice-others.qj").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn github_rate_limit_falls_back_to_raw_etag_and_url_sync_works() {
    let mut routes = HashMap::new();
    routes.insert(
        "/repos/iDvel/rime-ice/commits?path=cn_dicts&sha=main&per_page=1".to_owned(),
        MockResponse {
            status: 403,
            etag: None,
            body: "rate limit exceeded".to_owned(),
        },
    );
    routes.insert(
        "/iDvel/rime-ice/main/cn_dicts/8105.dict.yaml".to_owned(),
        MockResponse {
            status: 200,
            etag: Some("\"etag-8105\"".to_owned()),
            body: "---\nname: 8105\n...\n青\tqing\t800\n".to_owned(),
        },
    );
    routes.insert(
        "/custom/tech.tsv".to_owned(),
        MockResponse {
            status: 200,
            etag: Some("\"etag-tech\"".to_owned()),
            body: "液态玻璃\tye tai bo li\t500\n".to_owned(),
        },
    );
    let server = MockServer::start(routes);
    let endpoints = Endpoints {
        github_api: server.base_url.clone(),
        github_raw: server.base_url.clone(),
    };
    let dir = scratch("fallback-url");
    let dicts = dir.join("dicts");
    let state_path = dir.join(STATE_FILE);

    let subs = vec![
        Subscription {
            id: "rime-ice".to_owned(),
            name: "雾凇拼音".to_owned(),
            enabled: true,
            source: Source::GithubDir {
                repo: "iDvel/rime-ice".to_owned(),
                branch: "main".to_owned(),
                path: "cn_dicts".to_owned(),
                files: vec!["8105.dict.yaml".to_owned()],
            },
            license: "GPL-3.0-or-later".to_owned(),
        },
        Subscription {
            id: "tech".to_owned(),
            name: "技术词库".to_owned(),
            enabled: true,
            source: Source::Url {
                url: format!("{}/custom/tech.tsv", server.base_url),
            },
            license: String::new(),
        },
    ];

    let mut no_refs = Vec::new;
    let mut ignore = |_| {};
    let first = sync_subscriptions(
        &subs,
        &dicts,
        &state_path,
        &endpoints,
        &mut no_refs,
        &mut ignore,
    );
    assert_eq!((first.checked, first.updated, first.unchanged), (2, 2, 0));
    assert!(first.failed.is_empty());
    let tech = Dictionary::from_path(dicts.join("tech.qj")).unwrap();
    assert_eq!(
        tech.lookup(&["ye", "tai", "bo", "li"], false)[0].text,
        "液态玻璃"
    );

    // 再次同步：两个来源都命中 ETag 304
    let second = sync_subscriptions(
        &subs,
        &dicts,
        &state_path,
        &endpoints,
        &mut no_refs,
        &mut ignore,
    );
    assert_eq!(
        (second.checked, second.updated, second.unchanged),
        (2, 0, 2)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_rejects_path_traversal_and_insecure_urls() {
    let valid_url = Subscription {
        id: "tech_dict-1".to_owned(),
        name: "技术词库".to_owned(),
        enabled: true,
        source: Source::Url {
            url: "https://example.com/dicts/tech.dict.yaml".to_owned(),
        },
        license: "MIT".to_owned(),
    };
    assert!(valid_url.validate().is_ok());

    let bad_cases = [
        // 含路径穿越的 id
        Subscription {
            id: "../escape".to_owned(),
            ..valid_url.clone()
        },
        // 明文非本地 HTTP 链接
        Subscription {
            source: Source::Url {
                url: "http://example.com/dicts/tech.tsv".to_owned(),
            },
            ..valid_url.clone()
        },
        // 含空白字符的链接
        Subscription {
            source: Source::Url {
                url: "https://example.com/dicts/my dict.tsv".to_owned(),
            },
            ..valid_url.clone()
        },
        // 非法仓库格式与目录穿越
        Subscription {
            source: Source::GithubDir {
                repo: "owner/repo/extra".to_owned(),
                branch: "main".to_owned(),
                path: "cn_dicts".to_owned(),
                files: vec!["base.dict.yaml".to_owned()],
            },
            ..valid_url.clone()
        },
        Subscription {
            source: Source::GithubDir {
                repo: "iDvel/rime-ice".to_owned(),
                branch: "main".to_owned(),
                path: "../etc".to_owned(),
                files: vec!["base.dict.yaml".to_owned()],
            },
            ..valid_url.clone()
        },
        Subscription {
            source: Source::GithubDir {
                repo: "iDvel/rime-ice".to_owned(),
                branch: "main".to_owned(),
                path: "cn_dicts".to_owned(),
                files: vec!["../passwd".to_owned()],
            },
            ..valid_url
        },
    ];

    for bad in bad_cases {
        assert!(
            matches!(bad.validate(), Err(SyncError::InvalidSpec(_))),
            "非法订阅规格应被拒绝: {bad:?}"
        );
    }
}
