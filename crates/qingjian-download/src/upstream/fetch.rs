//! 并发拉取知意上游四档模型的元数据与 `config.json`（每条竞速 `hf-mirror.com` 与 `huggingface.co`）。

use super::catalog::{UpstreamSpec, ZHIYI_UPSTREAM_SPECS, hf_hosts};
use super::model::UpstreamModel;
use super::parse::{build_upstream_model, parse_model_info};
use crate::{DownloadError, fetch_small};

/// 同步拉取全部知意上游模型的最新清单（在后台线程调用）。
/// 只要至少成功拿到一条即返回成功（按 [`ZHIYI_UPSTREAM_SPECS`] 固定顺序排列）；全部失败返回最后一个错误。
pub fn fetch_zhiyi_models() -> Result<Vec<UpstreamModel>, DownloadError> {
    let hosts = hf_hosts();
    let mut handles = Vec::with_capacity(ZHIYI_UPSTREAM_SPECS.len());
    for spec in ZHIYI_UPSTREAM_SPECS {
        let hosts = hosts.clone();
        handles.push(std::thread::spawn(move || fetch_one(spec, &hosts)));
    }
    let mut models = Vec::with_capacity(ZHIYI_UPSTREAM_SPECS.len());
    let mut last_error = DownloadError::Unreachable;
    for handle in handles {
        match handle.join() {
            Ok(Ok(model)) => models.push(model),
            Ok(Err(error)) => last_error = error,
            Err(_) => last_error = DownloadError::NoThread("upstream fetch panicked".to_owned()),
        }
    }
    if models.is_empty() {
        return Err(last_error);
    }
    Ok(models)
}

fn fetch_one(spec: UpstreamSpec, hosts: &[String]) -> Result<UpstreamModel, DownloadError> {
    let api_urls: Vec<String> = hosts
        .iter()
        .map(|host| format!("{host}/api/models/{}?blobs=true", spec.repo))
        .collect();
    let info = fetch_small(api_urls, parse_model_info)?;

    let cfg_urls: Vec<String> = hosts
        .iter()
        .map(|host| format!("{host}/{}/raw/{}/config.json", spec.repo, info.sha))
        .collect();
    let config_bytes = fetch_small(cfg_urls, |bytes| Ok(bytes.to_vec())).ok();

    build_upstream_model(spec, &info, config_bytes.as_deref(), hosts)
}
