use std::ops::Deref;
use std::sync::Arc;

use memmap2::Mmap;

/// 一段 UTF-8 文本（arena）：从 TSV 解析出来时是自己的 `String`，从 `.qj` 打开时是映射文件里的一段，
/// 打开时校验过一次 UTF-8。对外都是 `&str`。
#[derive(Debug)]
pub enum Text {
    /// 内存里自己的。
    Owned(String),

    /// 映射文件里 `offset..offset + len` 的字节。
    Mapped {
        /// 整个文件的映射，多个分节共享。
        map: Arc<Mmap>,

        /// 正文起始偏移。
        offset: usize,

        /// 正文字节数。
        len: usize,
    },
}

impl Default for Text {
    fn default() -> Self {
        Self::Owned(String::new())
    }
}

/// 字节数达到该阈值才切分多线程做 UTF-8 校验：小分节开线程反而更慢。
const PARALLEL_UTF8_MIN_BYTES: usize = 2 * 1024 * 1024;

/// 校验整段字节是否合法 UTF-8；大分节按非续字节边界切块并发校验，语义与 `simdutf8::basic::from_utf8` 完全一致。
fn validate_utf8(bytes: &[u8]) -> bool {
    if bytes.len() < PARALLEL_UTF8_MIN_BYTES {
        return simdutf8::basic::from_utf8(bytes).is_ok();
    }
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let chunk_size = bytes.len().div_ceil(threads);
    let mut bounds = Vec::with_capacity(threads + 1);
    bounds.push(0usize);
    let mut pos = 0usize;
    while pos < bytes.len() {
        let mut next = (pos + chunk_size).min(bytes.len());
        // 向前跨过至多 3 个 UTF-8 续字节（10xxxxxx），落在下一个字符起点，绝不把合法多字节字符劈成两半；
        // 若原数据非法（例如连续 4 个续字节），下一块以续字节开头仍会被 simdutf8 拒掉。
        let limit = (next + 3).min(bytes.len());
        while next < limit && (bytes[next] & 0xC0) == 0x80 {
            next += 1;
        }
        if next > pos {
            bounds.push(next);
            pos = next;
        } else {
            break;
        }
    }
    if bounds.len() <= 2 {
        return simdutf8::basic::from_utf8(bytes).is_ok();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = bounds
            .windows(2)
            .skip(1)
            .map(|w| {
                let slice = &bytes[w[0]..w[1]];
                scope.spawn(move || simdutf8::basic::from_utf8(slice).is_ok())
            })
            .collect();
        let mut ok = simdutf8::basic::from_utf8(&bytes[bounds[0]..bounds[1]]).is_ok();
        for handle in handles {
            match handle.join() {
                Ok(chunk_ok) => ok &= chunk_ok,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        ok
    })
}

impl Text {
    /// 从映射里取一段并校验 UTF-8。
    pub(crate) fn mapped(map: Arc<Mmap>, offset: usize, len: usize) -> Option<Self> {
        let bytes = map.get(offset..offset + len)?;
        // 中文 arena 上 simdutf8 比标准库快 5–12 倍（实测见基准报告），大分节再按字符边界并发，语义与 `str::from_utf8` 相同。
        if !validate_utf8(bytes) {
            return None;
        }
        Some(Self::Mapped { map, offset, len })
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Owned(text) => text,
            Self::Mapped { map, offset, len } => {
                let bytes = &map[*offset..*offset + *len];
                // SAFETY: `Text::mapped` 构造时对这段字节做过 UTF-8 校验；数据文件只整体替换（写临时文件再改名）、
                // 从不就地修改，映射内容在生命周期内不变。这里不能再用带校验的版本：每次取 `&str` 都扫一遍几十 MB 的 arena。
                unsafe { std::str::from_utf8_unchecked(bytes) }
            }
        }
    }
}
