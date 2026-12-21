//! 在线词库订阅配置的读写与链接规范化测试。

use super::*;
use crate::Config;

#[test]
fn subscriptions_round_trip_and_match_serde_table() {
    let dir = std::env::temp_dir().join(format!("qingjian-sub-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");

    let rime = DictSubscription::rime_ice("雾凇拼音");
    let custom =
        DictSubscription::from_url("https://example.com/dicts/medical.dict.yaml", &["rime-ice"])
            .unwrap();
    assert!(rime.is_valid());
    assert!(custom.is_valid());
    assert_eq!(
        rime.output_stems(),
        [
            "rime-ice-base",
            "rime-ice-ext",
            "rime-ice-others",
            "rime-ice-8105",
        ]
    );
    assert_eq!(custom.id, "medical");
    assert_eq!(custom.output_stems(), ["medical"]);

    Config::set_dict_subscriptions(&path, &[rime.clone(), custom.clone()]).unwrap();
    let raw: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
    let loaded = Config::load(&path).unwrap();
    assert_eq!(loaded.dictionaries.subscriptions, [rime, custom]);
    let serialized = toml::Table::try_from(&loaded).unwrap();
    assert_eq!(
        serialized["dictionaries"]["subscriptions"],
        raw["dictionaries"]["subscriptions"]
    );

    Config::set_dict_subscriptions(&path, &[]).unwrap();
    let cleared = Config::load(&path).unwrap();
    assert!(cleared.dictionaries.subscriptions.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn normalizes_github_and_gitee_blob_urls_and_rejects_unsafe() {
    assert_eq!(
        normalize_remote_url("https://github.com/iDvel/rime-ice/blob/main/cn_dicts/base.dict.yaml")
            .as_deref(),
        Some("https://raw.githubusercontent.com/iDvel/rime-ice/main/cn_dicts/base.dict.yaml")
    );
    assert_eq!(
        normalize_remote_url(
            "https://gitee.com/seaworld/qingjian-vocabulary-bank/blob/master/a/b.tsv"
        )
        .as_deref(),
        Some("https://gitee.com/seaworld/qingjian-vocabulary-bank/raw/master/a/b.tsv")
    );
    assert!(normalize_remote_url("http://example.com/a.tsv").is_none());
    assert!(normalize_remote_url("file:///etc/passwd").is_none());
    assert!(normalize_remote_url("https://example.com/has space.tsv").is_none());

    let reserved = DictSubscription::from_url("https://example.com/base.dict.yaml", &[]).unwrap();
    assert_eq!(reserved.id, "sub-base");
    let dup =
        DictSubscription::from_url("https://example.com/base.dict.yaml", &["sub-base"]).unwrap();
    assert_eq!(dup.id, "sub-base-2");
}
