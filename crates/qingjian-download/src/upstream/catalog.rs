//! 知意上游 Hugging Face 模型清单定义与镜像主机表。

/// 可用它覆盖 Hugging Face 地址（本机起静态/mock 服务测试或自建内网镜像）。
const HF_MIRROR_ENV: &str = "QINGJIAN_HF_MIRROR";

/// 一条知意上游模型的静态映射：本地青简模型 id → Hugging Face 仓库与默认展示信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpstreamSpec {
    /// 与青简 `models/<id>/` 与 `[model] zhiyi_model` 一致的本地 id。
    pub id: &'static str,

    /// 卡片默认名称（与青简模型仓库口径一致）。
    pub name: &'static str,

    /// Hugging Face 仓库名（`<org>/<repo>`）。
    pub repo: &'static str,

    /// 无翻译兜底说明。
    pub description: &'static str,

    /// 是否标为推荐档。
    pub recommended: bool,
}

/// 知意官方维护的四档 Apache-2.0 上游模型（按展示顺序）。
pub const ZHIYI_UPSTREAM_SPECS: [UpstreamSpec; 4] = [
    UpstreamSpec {
        id: "zhiyi-flash",
        name: "知意 均衡",
        repo: "zhiyi-ime/zhiyi-ml-flash-E73M",
        description: "按前文挑首选，速度与准确度均衡",
        recommended: true,
    },
    UpstreamSpec {
        id: "zhiyi-feather",
        name: "知意 轻量",
        repo: "zhiyi-ime/zhiyi-zhen-feather-E25M",
        description: "按前文挑首选，适合配置较低的设备",
        recommended: false,
    },
    UpstreamSpec {
        id: "zhiyi-pumpkin",
        name: "知意 高精",
        repo: "zhiyi-ime/zhiyi-ml-pumpkin-E92M",
        description: "按前文挑首选，长上下文最高准确度",
        recommended: false,
    },
    UpstreamSpec {
        id: "zhiyi-mini",
        name: "知意 极速",
        repo: "zhiyi-ime/zhiyi-zhen-mini-E15M",
        description: "超轻量循环编码器模型，体积极小、响应最快",
        recommended: false,
    },
];

/// Hugging Face 镜像主机列表：大陆优先竞速 `hf-mirror.com`，海外直连 `huggingface.co`。
pub fn hf_hosts() -> Vec<String> {
    if let Ok(mirror) = std::env::var(HF_MIRROR_ENV) {
        let trimmed = mirror.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return vec![trimmed.to_owned()];
        }
    }
    vec![
        "https://hf-mirror.com".to_owned(),
        "https://huggingface.co".to_owned(),
    ]
}
