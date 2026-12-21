//! 云服务页的后台任务：测试连接与拉取模型列表，共用一套接口报错文案。

mod models;
mod test;

use qingjian_predict::PredictError;

use crate::i18n::{tr, tr_args};

pub use models::CloudModels;
pub use test::CloudTest;

/// 把云服务请求错误翻成给用户看的一句话。
pub(super) fn describe(error: &PredictError) -> String {
    match error {
        PredictError::MissingApiKey(_) => tr("cloud_test.no_key").to_owned(),
        PredictError::Timeout(ms) => tr_args("cloud_test.timeout", &[("ms", ms)]),
        PredictError::EmptyReply => tr("cloud_test.empty").to_owned(),
        PredictError::BudgetExhausted => tr("cloud_test.budget").to_owned(),
        PredictError::Encode(error) => tr_args("cloud_test.encode", &[("error", error)]),
        PredictError::Runtime(error) => tr_args("cloud_test.runtime", &[("error", error)]),
        PredictError::Api(error) => tr_args("cloud_test.api", &[("error", error)]),
    }
}
