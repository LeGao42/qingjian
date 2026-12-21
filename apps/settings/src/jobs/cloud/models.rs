//! 拉取当前接口支持的模型列表：在后台线程发 `GET {base_url}/models`，回来后缓存给模型下拉框用。

use std::sync::{Arc, Mutex};

use bamboo_slip::Waker;
use qingjian_predict::{ModelListFetch, PredictConfig, PredictError};

use super::describe;
use crate::i18n::tr_args;

type Outcome = (String, Result<Vec<String>, PredictError>);

#[derive(Default)]
pub struct CloudModels {
    /// 拉取线程放结果的地方（带上发起时的接口地址，避免切了接口后串台）。
    result: Arc<Mutex<Option<Outcome>>>,

    running: bool,

    /// 已缓存列表对应的归一化接口地址。
    base_url: String,

    /// 已拉取到的模型 ID 列表。
    models: Vec<String>,
}

impl CloudModels {
    pub fn running(&self) -> bool {
        self.running
    }

    /// 当前接口地址对应的已拉取模型；接口改了则返回空切片。
    pub fn models_for(&self, base_url: &str) -> &[String] {
        if normalize(base_url) == self.base_url {
            &self.models
        } else {
            &[]
        }
    }

    /// 清空已缓存列表（切换服务商或地址时用）。
    pub fn clear(&mut self) {
        self.base_url.clear();
        self.models.clear();
    }

    /// 发起拉取；缺少密钥或地址为空时当场返回报错文案。
    pub fn start(&mut self, config: &PredictConfig, waker: Option<Waker>) -> Result<(), String> {
        let fetch = ModelListFetch::start(config).map_err(|error| describe(&error))?;
        let base_url = normalize(&config.base_url);
        self.running = true;
        let result = Arc::clone(&self.result);
        std::thread::spawn(move || {
            let outcome = fetch.wait();
            if let Ok(mut slot) = result.lock() {
                *slot = Some((base_url, outcome));
            }
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Ok(())
    }

    /// 结果到了就取走；成功时缓存列表并返回提示句。
    pub fn finish(&mut self) -> Option<String> {
        let (base_url, outcome) = self.result.lock().ok()?.take()?;
        self.running = false;
        Some(match outcome {
            Ok(models) => {
                let count = models.len();
                self.base_url = base_url;
                self.models = models;
                tr_args("cloud.models_fetched", &[("n", &count)])
            }
            Err(error) => tr_args("cloud.models_failed", &[("error", &describe(&error))]),
        })
    }
}

fn normalize(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}
