//! 导入词库时的可选覆写：目标文件名主干与写入 `.qj` 的元数据字段。

use qingjian_format::Metadata;

/// 导入覆写项；未指定的字段沿用源文件主干与词库自身元数据。
#[derive(Debug, Clone, Default)]
pub struct ImportOptions<'a> {
    /// 目标 `.qj` 的文件名主干（不含 `.qj`）；为 `None` 时取源文件主干。
    pub stem: Option<&'a str>,

    /// 写进 `.qj` 元数据的展示名。
    pub name: Option<&'a str>,

    /// 写进 `.qj` 元数据的版本标识（例如提交短哈希或修订日期）。
    pub version: Option<&'a str>,

    /// 写进 `.qj` 元数据的许可证（SPDX 标识）。
    pub license: Option<&'a str>,

    /// 写进 `.qj` 元数据的来源说明（例如远程下载地址）。
    pub source: Option<&'a str>,
}

impl ImportOptions<'_> {
    /// 把指定的元数据字段覆写到 `metadata` 上，未指定的字段原样保留。
    pub(crate) fn apply(&self, metadata: &mut Metadata) {
        if let Some(name) = self.name
            && !name.is_empty()
        {
            metadata.name = name.to_owned();
        }
        if let Some(version) = self.version
            && !version.is_empty()
        {
            metadata.version = version.to_owned();
        }
        if let Some(license) = self.license
            && !license.is_empty()
        {
            metadata.license = license.to_owned();
        }
        if let Some(source) = self.source
            && !source.is_empty()
        {
            metadata.source = source.to_owned();
        }
    }
}
