//! 知意上游模型源（Hugging Face `zhiyi-ime`）：直连检查上游最新模型、校验架构兼容性并生成多文件下载目标。
//! 大陆自动竞速 `hf-mirror.com` 与 `huggingface.co`（设 `QINGJIAN_HF_MIRROR` 可指向自建镜像或本地测试服务）。

mod catalog;
mod fetch;
mod model;
mod parse;

#[cfg(test)]
mod tests;

pub use catalog::{UpstreamSpec, ZHIYI_UPSTREAM_SPECS, hf_hosts};
pub use fetch::fetch_zhiyi_models;
pub use model::UpstreamModel;
