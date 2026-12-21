//! 朗读英文候选或外文译词：macOS 使用系统自带的 `/usr/bin/say`，不联网、不进安装包。
//!
//! 专用后台线程按队列顺序朗读；连续快按时只读最新一条，免得积压一串旧词。

#[cfg(not(test))]
use std::process::Command;
#[cfg(not(test))]
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::mpsc::{self, Sender};

#[cfg(not(test))]
static SENDER: OnceLock<Sender<String>> = OnceLock::new();

/// 朗读一个词：立刻返回，合成在后台线程里执行。
pub fn speak(word: &str) {
    #[cfg(not(test))]
    speak_macos(word);

    #[cfg(test)]
    let _ = word;
}

#[cfg(not(test))]
fn speak_macos(word: &str) {
    let sender = SENDER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("speech".to_owned())
            .spawn(move || worker(receiver))
            .expect("failed to spawn the speech thread");
        sender
    });
    if sender.send(word.to_owned()).is_err() {
        tracing::warn!("speech thread has exited, not speaking this time");
    }
}

#[cfg(not(test))]
fn worker(receiver: mpsc::Receiver<String>) {
    while let Ok(mut word) = receiver.recv() {
        // 连续快按只读最后一条，避免排队播报过时候选
        while let Ok(newer) = receiver.try_recv() {
            word = newer;
        }
        match Command::new("/usr/bin/say").arg("--").arg(&word).status() {
            Ok(status) if status.success() => tracing::info!(word, "finished speaking"),
            Ok(status) => tracing::warn!(%status, word, "speaking exited non-zero"),
            Err(error) => tracing::warn!(%error, word, "speaking failed"),
        }
    }
}
