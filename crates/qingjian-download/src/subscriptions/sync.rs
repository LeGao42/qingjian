//! 在线词库订阅同步实现：支持 GitHub 目录（按提交哈希 + 逐文件 ETag 增量更新，限流时退回直连 Raw）与单文件直链（ETag / Last-Modified）。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use qingjian_dictionary::Dictionary;
use qingjian_dictionary::import::{
    ImportOptions, has_words_without_reading, import_dictionary_with,
};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use serde::Deserialize;

use crate::DownloadError;
use crate::http::client;

use super::spec::strip_extension;
use super::{
    Endpoints, EntryState, Source, Subscription, SyncError, SyncProgress, SyncReport, SyncState,
};

/// 单份远程词库下载上限（128 MiB），防止误填非词库大文件把磁盘撑满。
const MAX_DICT_BYTES: u64 = 128 * 1024 * 1024;

/// GitHub Commits API 响应上限（256 KiB）。
const MAX_API_BYTES: usize = 256 * 1024;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 同步给定的全部启用订阅，原子更新 `state_path` 里的缓存状态并返回汇总报告。
///
/// `load_references` 惰性加载随包参考词库：只有在遇到无拼音词表（如 `tencent.dict.yaml`）时才调用一次。
pub fn sync_subscriptions(
    subscriptions: &[Subscription],
    dicts_dir: &Path,
    state_path: &Path,
    endpoints: &Endpoints,
    load_references: &mut dyn FnMut() -> Vec<Dictionary>,
    on_progress: &mut dyn FnMut(SyncProgress),
) -> SyncReport {
    let mut state = SyncState::load(state_path);
    let mut report = SyncReport::default();
    let enabled: Vec<&Subscription> = subscriptions.iter().filter(|sub| sub.enabled).collect();
    if enabled.is_empty() {
        return report;
    }

    let client = match client() {
        Ok(client) => client,
        Err(error) => {
            for sub in &enabled {
                report
                    .failed
                    .push((sub.name.clone(), SyncError::Http(error.clone())));
            }
            return report;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let err = DownloadError::CantStart(error.to_string());
            for sub in &enabled {
                report
                    .failed
                    .push((sub.name.clone(), SyncError::Http(err.clone())));
            }
            return report;
        }
    };

    let mut references = LazyReferences::new(load_references);
    let mut any_checked = false;

    for sub in enabled {
        report.checked += 1;
        let previous = state.entries.get(&sub.id).cloned().unwrap_or_default();
        let outcome = match sub.validate() {
            Ok(()) => match &sub.source {
                Source::GithubDir {
                    repo,
                    branch,
                    path,
                    files,
                } => sync_github_dir(
                    &runtime,
                    &client,
                    sub,
                    GithubSource {
                        repo,
                        branch,
                        path,
                        files,
                    },
                    &previous,
                    dicts_dir,
                    endpoints,
                    &mut references,
                    on_progress,
                ),
                Source::Url { url } => sync_url(
                    &runtime,
                    &client,
                    sub,
                    url,
                    &previous,
                    dicts_dir,
                    &mut references,
                    on_progress,
                ),
            },
            Err(error) => Err(error),
        };
        match outcome {
            Ok(outcome) => {
                any_checked = true;
                if outcome.changed {
                    report.updated += 1;
                } else {
                    report.unchanged += 1;
                }
                report.imported_stems.extend(outcome.imported_stems);
                state.entries.insert(sub.id.clone(), outcome.state);
            }
            Err(error) => {
                tracing::warn!(id = %sub.id, %error, "dictionary subscription sync failed");
                let mut failed_state = previous;
                failed_state.last_error = Some(error.to_string());
                state.entries.insert(sub.id.clone(), failed_state);
                report.failed.push((sub.name.clone(), error));
            }
        }
    }

    if any_checked {
        state.checked_at = SyncState::now();
    }
    if let Err(error) = state.save(state_path) {
        tracing::warn!(path = %state_path.display(), %error, "failed to save subscription state");
    }
    report
}

/// 把被取消勾选或移除的订阅词库挪到 `dicts_dir/removed/`，输入法 1 秒内自动卸载。
pub fn remove_managed_files(dicts_dir: &Path, stems: &[String]) {
    if stems.is_empty() {
        return;
    }
    let removed_dir = dicts_dir.join("removed");
    for stem in stems {
        let path = dicts_dir.join(format!("{stem}.qj"));
        if !path.is_file() {
            continue;
        }
        if let Err(error) = std::fs::create_dir_all(&removed_dir)
            .and_then(|()| std::fs::rename(&path, removed_dir.join(format!("{stem}.qj"))))
        {
            tracing::warn!(path = %path.display(), %error, "failed to move removed subscription dictionary");
        }
    }
}

struct GithubSource<'a> {
    repo: &'a str,
    branch: &'a str,
    path: &'a str,
    files: &'a [String],
}

struct SingleOutcome {
    state: EntryState,
    changed: bool,
    imported_stems: Vec<String>,
}

struct LazyReferences<'a> {
    loader: &'a mut dyn FnMut() -> Vec<Dictionary>,
    loaded: Option<Vec<Dictionary>>,
}

impl<'a> LazyReferences<'a> {
    fn new(loader: &'a mut dyn FnMut() -> Vec<Dictionary>) -> Self {
        Self {
            loader,
            loaded: None,
        }
    }

    fn get(&mut self) -> &[Dictionary] {
        self.loaded.get_or_insert_with(|| (self.loader)())
    }
}

#[derive(Deserialize)]
struct GithubCommit {
    sha: String,
}

enum CommitCheck {
    NotModified,
    Commit { sha: String, etag: Option<String> },
    RateLimited,
}

#[allow(clippy::too_many_arguments)]
fn sync_github_dir(
    runtime: &tokio::runtime::Runtime,
    client: &reqwest::Client,
    sub: &Subscription,
    src: GithubSource<'_>,
    previous: &EntryState,
    dicts_dir: &Path,
    endpoints: &Endpoints,
    references: &mut LazyReferences<'_>,
    on_progress: &mut dyn FnMut(SyncProgress),
) -> Result<SingleOutcome, SyncError> {
    let selected_stems: Vec<String> = src
        .files
        .iter()
        .map(|file| sub.stem_for_file(file))
        .collect();
    let stale: Vec<String> = previous
        .files
        .iter()
        .filter(|stem| !selected_stems.contains(stem))
        .cloned()
        .collect();

    if src.files.is_empty() {
        remove_managed_files(dicts_dir, &stale);
        return Ok(SingleOutcome {
            state: EntryState {
                files: Vec::new(),
                file_etags: BTreeMap::new(),
                file_entries: BTreeMap::new(),
                entries_count: 0,
                last_error: None,
                ..previous.clone()
            },
            changed: !stale.is_empty(),
            imported_stems: Vec::new(),
        });
    }

    let all_present = selected_stems
        .iter()
        .all(|stem| dicts_dir.join(format!("{stem}.qj")).is_file());

    on_progress(SyncProgress {
        subscription_id: sub.id.clone(),
        subscription_name: sub.name.clone(),
        file: String::new(),
        done_files: 0,
        total_files: src.files.len(),
    });

    let api_etag = all_present.then_some(previous.etag.as_deref()).flatten();
    let commit = runtime.block_on(fetch_latest_commit(client, &src, endpoints, api_etag))?;

    let (target_ref, new_api_etag, revision_for_meta, revision_changed) = match commit {
        CommitCheck::NotModified if all_present => {
            remove_managed_files(dicts_dir, &stale);
            let mut next = previous.clone();
            next.files = selected_stems;
            next.file_entries
                .retain(|stem, _| next.files.contains(stem));
            next.entries_count = next.file_entries.values().sum();
            next.last_error = None;
            return Ok(SingleOutcome {
                state: next,
                changed: !stale.is_empty(),
                imported_stems: Vec::new(),
            });
        }
        CommitCheck::Commit { sha, etag } => {
            let same = sha == previous.revision;
            if same && all_present {
                remove_managed_files(dicts_dir, &stale);
                let mut next = previous.clone();
                next.etag = etag.or(next.etag);
                next.files = selected_stems;
                next.file_entries
                    .retain(|stem, _| next.files.contains(stem));
                next.entries_count = next.file_entries.values().sum();
                next.last_error = None;
                return Ok(SingleOutcome {
                    state: next,
                    changed: !stale.is_empty(),
                    imported_stems: Vec::new(),
                });
            }
            (
                sha.clone(),
                etag.or_else(|| previous.etag.clone()),
                sha,
                !same,
            )
        }
        // GitHub API 限流（403 / 429）或 304 但本地缺文件：退回直接按分支拉 Raw 并用逐文件 ETag 判重
        CommitCheck::RateLimited | CommitCheck::NotModified => {
            let rev = if previous.revision.is_empty() {
                src.branch.to_owned()
            } else {
                previous.revision.clone()
            };
            (src.branch.to_owned(), previous.etag.clone(), rev, true)
        }
    };

    let short_version = if revision_for_meta.len() >= 7
        && revision_for_meta.bytes().all(|b| b.is_ascii_hexdigit())
    {
        revision_for_meta[..7].to_owned()
    } else {
        revision_for_meta.clone()
    };

    let mut file_etags = previous.file_etags.clone();
    let mut file_entries = previous.file_entries.clone();
    let mut imported_stems = Vec::new();
    let mut any_downloaded = false;

    for (index, file) in src.files.iter().enumerate() {
        on_progress(SyncProgress {
            subscription_id: sub.id.clone(),
            subscription_name: sub.name.clone(),
            file: file.clone(),
            done_files: index,
            total_files: src.files.len(),
        });

        let stem = sub.stem_for_file(file);
        let target_exists = dicts_dir.join(format!("{stem}.qj")).is_file();
        if !revision_changed && target_exists {
            continue;
        }
        let url = raw_file_url(&endpoints.github_raw, src.repo, &target_ref, src.path, file);
        let cond_etag = target_exists
            .then(|| file_etags.get(file).map(String::as_str))
            .flatten();

        let fetched = runtime.block_on(download_to_temp(client, &url, file, cond_etag, None))?;
        match fetched {
            Downloaded::NotModified => {}
            Downloaded::File { path, etag, .. } => {
                let display_name = format!("{} · {}", sub.name, strip_extension(file));
                let compile_result = compile_downloaded(
                    &path,
                    dicts_dir,
                    &stem,
                    &display_name,
                    &short_version,
                    &sub.license,
                    &url,
                    file,
                    references,
                );
                let _ = std::fs::remove_file(&path);
                let entries = compile_result?;
                if let Some(etag) = etag {
                    file_etags.insert(file.clone(), etag);
                }
                file_entries.insert(stem.clone(), entries);
                imported_stems.push(stem);
                any_downloaded = true;
            }
        }
    }

    remove_managed_files(dicts_dir, &stale);
    file_etags.retain(|file, _| src.files.iter().any(|wanted| wanted == file));
    file_entries.retain(|stem, _| selected_stems.contains(stem));
    let entries_count: usize = file_entries.values().sum();
    let changed = any_downloaded || !stale.is_empty();

    Ok(SingleOutcome {
        state: EntryState {
            revision: revision_for_meta,
            etag: new_api_etag,
            last_modified: None,
            synced_at: if changed || previous.synced_at == 0 {
                SyncState::now()
            } else {
                previous.synced_at
            },
            files: selected_stems,
            file_etags,
            file_entries,
            entries_count,
            last_error: None,
        },
        changed,
        imported_stems,
    })
}

#[allow(clippy::too_many_arguments)]
fn sync_url(
    runtime: &tokio::runtime::Runtime,
    client: &reqwest::Client,
    sub: &Subscription,
    url: &str,
    previous: &EntryState,
    dicts_dir: &Path,
    references: &mut LazyReferences<'_>,
    on_progress: &mut dyn FnMut(SyncProgress),
) -> Result<SingleOutcome, SyncError> {
    let file_hint = url
        .split(['?', '#'])
        .next()
        .and_then(|base| base.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .unwrap_or("dictionary.dict.yaml");

    on_progress(SyncProgress {
        subscription_id: sub.id.clone(),
        subscription_name: sub.name.clone(),
        file: file_hint.to_owned(),
        done_files: 0,
        total_files: 1,
    });

    let target_exists = dicts_dir.join(format!("{}.qj", sub.id)).is_file();
    let cond_etag = target_exists.then_some(previous.etag.as_deref()).flatten();
    let cond_modified = target_exists
        .then_some(previous.last_modified.as_deref())
        .flatten();

    let fetched = runtime.block_on(download_to_temp(
        client,
        url,
        file_hint,
        cond_etag,
        cond_modified,
    ))?;
    match fetched {
        Downloaded::NotModified => {
            let mut next = previous.clone();
            next.last_error = None;
            Ok(SingleOutcome {
                state: next,
                changed: false,
                imported_stems: Vec::new(),
            })
        }
        Downloaded::File {
            path,
            etag,
            last_modified,
        } => {
            let version = etag
                .as_deref()
                .map(|tag| {
                    tag.trim_matches('"')
                        .trim_start_matches("W/")
                        .trim_matches('"')
                })
                .filter(|tag| !tag.is_empty())
                .map(|tag| tag.chars().take(12).collect::<String>())
                .unwrap_or_else(|| SyncState::now().to_string());
            let compile_result = compile_downloaded(
                &path,
                dicts_dir,
                &sub.id,
                &sub.name,
                &version,
                &sub.license,
                url,
                file_hint,
                references,
            );
            let _ = std::fs::remove_file(&path);
            let entries = compile_result?;
            let mut file_entries = BTreeMap::new();
            file_entries.insert(sub.id.clone(), entries);
            Ok(SingleOutcome {
                state: EntryState {
                    revision: version,
                    etag,
                    last_modified,
                    synced_at: SyncState::now(),
                    files: vec![sub.id.clone()],
                    file_etags: BTreeMap::new(),
                    file_entries,
                    entries_count: entries,
                    last_error: None,
                },
                changed: true,
                imported_stems: vec![sub.id.clone()],
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_downloaded(
    temp_path: &Path,
    dicts_dir: &Path,
    stem: &str,
    display_name: &str,
    version: &str,
    license: &str,
    source_url: &str,
    file_label: &str,
    references: &mut LazyReferences<'_>,
) -> Result<usize, SyncError> {
    let options = ImportOptions {
        stem: Some(stem),
        name: Some(display_name),
        version: (!version.is_empty()).then_some(version),
        license: (!license.is_empty()).then_some(license),
        source: Some(source_url),
    };
    let needs_refs = !qingjian_format::Container::is_qj(temp_path)
        && !qingjian_format::qjz::is_qjz(temp_path)
        && std::fs::read_to_string(temp_path).is_ok_and(|text| has_words_without_reading(&text));
    let done = if needs_refs {
        let borrowed: Vec<&Dictionary> = references.get().iter().collect();
        import_dictionary_with(temp_path, dicts_dir, &options, &borrowed)
    } else {
        import_dictionary_with(temp_path, dicts_dir, &options, &[])
    }
    .map_err(|error| SyncError::Compile {
        file: file_label.to_owned(),
        reason: error.to_string(),
    })?;
    tracing::info!(
        stem,
        entries = done.imported.entries,
        version,
        "subscription dictionary compiled"
    );
    Ok(done.imported.entries)
}

async fn fetch_latest_commit(
    client: &reqwest::Client,
    src: &GithubSource<'_>,
    endpoints: &Endpoints,
    if_none_match: Option<&str>,
) -> Result<CommitCheck, SyncError> {
    let base = endpoints.github_api.trim_end_matches('/');
    let url = if src.path.is_empty() {
        format!(
            "{base}/repos/{}/commits?sha={}&per_page=1",
            src.repo, src.branch
        )
    } else {
        format!(
            "{base}/repos/{}/commits?path={}&sha={}&per_page=1",
            src.repo, src.path, src.branch
        )
    };
    let mut request = client
        .get(&url)
        .header(ACCEPT, "application/vnd.github+json");
    if let Some(etag) = if_none_match {
        request = request.header(IF_NONE_MATCH, etag);
    }
    let mut response = request.send().await.map_err(classify)?;
    let status = response.status();
    if status == StatusCode::NOT_MODIFIED {
        return Ok(CommitCheck::NotModified);
    }
    if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
        tracing::warn!(
            repo = src.repo,
            status = status.as_u16(),
            "GitHub API rate limited, falling back to raw ETag check"
        );
        return Ok(CommitCheck::RateLimited);
    }
    if !status.is_success() {
        return Err(SyncError::Http(DownloadError::Status(status.as_u16())));
    }
    let etag = header_string(&response, ETAG);
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(classify)? {
        if bytes.len() + chunk.len() > MAX_API_BYTES {
            return Err(SyncError::GithubResponse("response too large".to_owned()));
        }
        bytes.extend_from_slice(&chunk);
    }
    let commits: Vec<GithubCommit> = serde_json::from_slice(&bytes)
        .map_err(|error| SyncError::GithubResponse(error.to_string()))?;
    let Some(latest) = commits.into_iter().next() else {
        return Err(SyncError::GithubResponse(
            "empty commit list for path".to_owned(),
        ));
    };
    Ok(CommitCheck::Commit {
        sha: latest.sha,
        etag,
    })
}

enum Downloaded {
    NotModified,
    File {
        path: PathBuf,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

async fn download_to_temp(
    client: &reqwest::Client,
    url: &str,
    file_hint: &str,
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
) -> Result<Downloaded, SyncError> {
    let mut request = client.get(url);
    if let Some(etag) = if_none_match {
        request = request.header(IF_NONE_MATCH, etag);
    }
    if let Some(modified) = if_modified_since {
        request = request.header(IF_MODIFIED_SINCE, modified);
    }
    let mut response = request.send().await.map_err(classify)?;
    let status = response.status();
    if status == StatusCode::NOT_MODIFIED {
        return Ok(Downloaded::NotModified);
    }
    if !status.is_success() {
        return Err(SyncError::Http(DownloadError::Status(status.as_u16())));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_DICT_BYTES)
    {
        return Err(SyncError::Http(DownloadError::TooLarge));
    }
    let etag = header_string(&response, ETAG);
    let last_modified = header_string(&response, LAST_MODIFIED);

    let safe_hint: String = file_hint
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let suffix = if safe_hint.is_empty() {
        "dict.yaml"
    } else {
        &safe_hint
    };
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_path = std::env::temp_dir().join(format!(
        "qingjian-sub-{}-{seq}-{suffix}",
        std::process::id()
    ));
    let mut file = File::create(&temp_path).map_err(|error| SyncError::Io(error.to_string()))?;
    let mut written: u64 = 0;
    while let Some(chunk) = response.chunk().await.map_err(classify)? {
        written = written.saturating_add(chunk.len() as u64);
        if written > MAX_DICT_BYTES {
            drop(file);
            let _ = std::fs::remove_file(&temp_path);
            return Err(SyncError::Http(DownloadError::TooLarge));
        }
        if let Err(error) = file.write_all(&chunk) {
            drop(file);
            let _ = std::fs::remove_file(&temp_path);
            return Err(SyncError::Io(error.to_string()));
        }
    }
    if let Err(error) = file.flush() {
        drop(file);
        let _ = std::fs::remove_file(&temp_path);
        return Err(SyncError::Io(error.to_string()));
    }
    Ok(Downloaded::File {
        path: temp_path,
        etag,
        last_modified,
    })
}

fn raw_file_url(raw_base: &str, repo: &str, reference: &str, path: &str, file: &str) -> String {
    let base = raw_base.trim_end_matches('/');
    if path.is_empty() {
        format!("{base}/{repo}/{reference}/{file}")
    } else {
        format!("{base}/{repo}/{reference}/{path}/{file}")
    }
}

fn header_string(
    response: &reqwest::Response,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn classify(error: reqwest::Error) -> SyncError {
    tracing::debug!(?error, "subscription HTTP request failed");
    let download = if error.is_timeout() {
        DownloadError::Timeout
    } else if let Some(status) = error.status() {
        DownloadError::Status(status.as_u16())
    } else if error.is_connect() {
        DownloadError::Unreachable
    } else {
        DownloadError::Network(error.to_string())
    };
    SyncError::Http(download)
}
