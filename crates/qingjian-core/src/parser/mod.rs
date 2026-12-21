//! 拼音切分：把无分隔的拼音串切成音节序列。
//!
//! 支持全拼、简拼（声母缩写 `kf` → `k f`）与两者混用（`kaif`、`kfa`），输入允许用 `'` 强制分隔（`xi'an`）。
//! 末尾允许一个未打完的音节前缀（`zho` → `zho…`）。每种切分里每个音节标记是否完整，
//! 查词时完整音节精确匹配、不完整音节按前缀匹配。双拼、模糊音后续在这里扩展，接口保持不变。

mod error;

use std::cell::Cell;

thread_local! {
    /// 零声母简写开关（`aquan` 的 `a` 当 `an`、`e'liao` 的 `e` 当 `er`），缺省关。
    ///
    /// 放线程本地而不是全局静态：测试并行跑，一条用例打开它不该影响别的用例；
    /// 引擎在哪个线程上跑就用哪个线程的设定。
    static ZERO_INITIAL: Cell<bool> = const { Cell::new(false) };
}

/// 打开 / 关闭零声母简写。缺省关，关着时切分与不带这个功能完全一致。
pub fn set_zero_initial_abbreviation(on: bool) {
    ZERO_INITIAL.with(|flag| flag.set(on));
}

/// 当前线程上零声母简写开没开。
fn zero_initial_enabled() -> bool {
    ZERO_INITIAL.with(Cell::get)
}

mod segmentation;
mod syllable;
mod trie;

use std::borrow::Cow;
use std::cmp::Reverse;

pub use error::ParseError;
pub use segmentation::{Segmentation, Syllable};
pub use syllable::{INITIALS, MAX_SYLLABLE_LEN, RARE_SYLLABLES, SYLLABLES};
pub(crate) use trie::SyllableTrie;

use syllable::{initial_lengths, zero_initial_syllables};
use trie::SYLLABLE_TRIE;

pub fn is_syllable(s: &str) -> bool {
    SYLLABLE_TRIE.contains(s)
}

/// `s` 是否为某个合法音节的**真**前缀（不包含它自己就是完整音节的情况）。
pub fn is_syllable_prefix(s: &str) -> bool {
    SYLLABLE_TRIE.is_proper_prefix(s)
}

/// 一个音节按《汉语拼音方案》显示的写法：ü 敲成 `v`（或 `lue` / `nue` 的 `u`），l、n 后写 `ü`（`lve` → `lüe`、`nv` → `nü`），
/// j、q、x、y 后省去两点写 `u`（`qv` → `qu`、`jvan` → `juan`、`yvn` → `yun`）。
/// 只给拼音行用，输入日志、云端请求与学习仍用敲法。换的是一个字符，按字符数算的光标位置不受影响。
pub fn umlaut_spelling(syllable: &str) -> Cow<'_, str> {
    let lower: Vec<u8> = syllable
        .bytes()
        .take(3)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    let umlaut = match lower[..] {
        [b'l' | b'n', b'v', ..] | [b'l' | b'n', b'u', b'e'] => true,
        [b'j' | b'q' | b'x' | b'y', b'v', ..] => false,
        _ => return Cow::Borrowed(syllable),
    };
    // Shift 敲的大写（`LVe`）保留大小写
    let vowel = match (umlaut, syllable.as_bytes()[1].is_ascii_uppercase()) {
        (true, true) => "Ü",
        (true, false) => "ü",
        (false, true) => "U",
        (false, false) => "u",
    };
    Cow::Owned(format!("{}{vowel}{}", &syllable[..1], &syllable[2..]))
}

/// `text` 能否切成每个音节都完整的拼音。只回答是否，不产生切分、不分配音节：
/// 纠错要对上千个变体逐个问这个问题，先用它过滤，剩下的几个再做真正的切分。只认小写字母。
pub fn is_fully_segmentable(text: &str) -> bool {
    is_fully_segmentable_with_extra(text, None)
}

/// 同 [`is_fully_segmentable`]，附带模糊音补充音节表 `extra` 时一并认可其中的完整音节。
pub(crate) fn is_fully_segmentable_with_extra(text: &str, extra: Option<&SyllableTrie>) -> bool {
    let n = text.len();
    if n == 0 {
        return false;
    }
    if n <= 63 {
        let mut reachable: u64 = 1;
        for start in 0..n {
            if (reachable & (1u64 << start)) == 0 {
                continue;
            }
            let rest = &text[start..];
            for len in SYLLABLE_TRIE.matches(rest).lengths() {
                reachable |= 1u64 << (start + len);
            }
            if let Some(extra) = extra {
                for len in extra.matches(rest).lengths() {
                    reachable |= 1u64 << (start + len);
                }
            }
        }
        return (reachable & (1u64 << n)) != 0;
    }
    let mut reachable = vec![false; n + 1];
    reachable[0] = true;
    for start in 0..n {
        if !reachable[start] {
            continue;
        }
        let rest = &text[start..];
        for len in SYLLABLE_TRIE.matches(rest).lengths() {
            reachable[start + len] = true;
        }
        if let Some(extra) = extra {
            for len in extra.matches(rest).lengths() {
                reachable[start + len] = true;
            }
        }
    }
    reachable[n]
}

/// `text` 能否切成「全完整音节，或至少 1 个完整音节 + 末尾 1 个残缺音节」：与 `correction::loose_segmentation`
/// 的必要条件一致，用栈上 `u64` 位掩码无堆分配快速挡掉不合法变体。
pub(crate) fn is_loosely_segmentable(text: &str) -> bool {
    let n = text.len();
    if n == 0 {
        return false;
    }
    if zero_initial_enabled() || n > 63 {
        return true;
    }
    let mut reachable: u64 = 1;
    for start in 0..n {
        if (reachable & (1u64 << start)) == 0 {
            continue;
        }
        let rest = &text[start..];
        let matches = SYLLABLE_TRIE.matches(rest);
        for len in matches.lengths() {
            reachable |= 1u64 << (start + len);
        }
        if start > 0
            && (matches.whole_is_prefix || initial_lengths(rest).any(|len| len == rest.len()))
        {
            return true;
        }
    }
    (reachable & (1u64 << n)) != 0
}

/// 切分上限。简拼让歧义切分数量指数增长，每个位置只保留这么多种最优切分。
const MAX_SEGMENTATIONS: usize = 8;

/// 切分。返回按「音节少、不完整音节少、模糊补充音节少、前面的音节长」排序的切分，最多 `MAX_SEGMENTATIONS` 种。
pub fn segment(input: &str) -> Result<Vec<Segmentation>, ParseError> {
    segment_with_extra(input, None)
}

/// 同 [`segment`]，但将 `extra` 里的模糊音补充音节视为完整音节参与切分；同时保留标准音节表的最优完整切分，
/// 避免长句里多处模糊碰撞把标准切分挤出 `MAX_SEGMENTATIONS`。
pub(crate) fn segment_with_extra(
    input: &str,
    extra: Option<&SyllableTrie>,
) -> Result<Vec<Segmentation>, ParseError> {
    let Some(extra) = extra else {
        return segment_inner(input, None);
    };
    let mut results = segment_inner(input, Some(extra))?;
    if let Ok(standard) = segment_inner(input, None) {
        let complete_std: Vec<Segmentation> = standard
            .into_iter()
            .filter(|s| s.incomplete_count() == 0)
            .collect();
        if let Some(preserved) = complete_std.first().cloned() {
            results.extend(complete_std);
            prune(&mut results);
            if !results.contains(&preserved) && !results.is_empty() {
                *results.last_mut().expect("non-empty") = preserved;
            }
        }
    }
    Ok(results)
}

fn segment_inner(
    input: &str,
    extra: Option<&SyllableTrie>,
) -> Result<Vec<Segmentation>, ParseError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(ParseError::Empty);
    }
    for (position, ch) in input.chars().enumerate() {
        if !(ch.is_ascii_lowercase() || ch == '\'') {
            return Err(ParseError::InvalidChar {
                position: position + 1,
                ch,
            });
        }
    }

    // 按 `'` 切成若干段，各段独立切分后做笛卡尔积；只有最后一段允许残缺音节。
    let chunks: Vec<&str> = input.split('\'').filter(|c| !c.is_empty()).collect();
    if chunks.is_empty() {
        return Err(ParseError::NoSegmentation);
    }
    let mut results: Vec<Segmentation> = vec![Segmentation {
        syllables: Vec::new(),
    }];
    for (index, chunk) in chunks.iter().enumerate() {
        let is_last = index + 1 == chunks.len();
        let options = segment_chunk(chunk, is_last, extra);
        if options.is_empty() {
            return Err(ParseError::NoSegmentation);
        }
        let mut next = Vec::with_capacity(results.len() * options.len());
        for base in &results {
            for option in &options {
                let mut syllables = base.syllables.clone();
                syllables.extend(option.syllables.iter().cloned());
                next.push(Segmentation { syllables });
            }
        }
        // 双拼长串解码后按 `'` 能分成几十段：只在最后 prune 的话每段相乘是 8×2^k，几十段就上 GB
        prune(&mut next);
        results = next;
    }
    prune(&mut results);
    Ok(results)
}

/// 排序并截断到 [`MAX_SEGMENTATIONS`]。
fn prune(segmentations: &mut Vec<Segmentation>) {
    segmentations.sort_by_cached_key(sort_key);
    segmentations.dedup();
    segmentations.truncate(MAX_SEGMENTATIONS);
}

/// 音节少的优先；同音节数时不完整音节少、模糊补充音节少的优先（`tuangou` 优先 `tuan gou` 而非 `tuang ou`）；
/// 再同则不含生僻音节的优先（`biangeng` 是 bian geng，不是 biang eng），最后前面的音节越长越优先（贪心的结果排最前）。
fn sort_key(
    segmentation: &Segmentation,
) -> (usize, usize, usize, usize, usize, Vec<Reverse<usize>>) {
    (
        segmentation.syllables.len(),
        // 用零声母简写顶出来的切分（`aquan` 的 `a` 当 `an`）排在真正的全拼切分后面：
        // 串里本来切得出完整音节时，不能因为多了一条一样长的简写切法就让词频把正常整句挤下去
        segmentation
            .syllables
            .iter()
            .filter(|s| s.implied.is_some() && !s.implied_separate)
            .count(),
        segmentation.incomplete_count(),
        segmentation.fuzzy_count(),
        segmentation
            .syllables
            .iter()
            .filter(|s| RARE_SYLLABLES.contains(&s.text.as_str()))
            .count(),
        segmentation
            .syllables
            .iter()
            .map(|s| Reverse(s.text.len()))
            .collect(),
    )
}

/// 切分 DP 的轻量回指节点：全程零 `String` / `Vec<Syllable>` 堆分配，仅在末尾把胜出的至多
/// [`MAX_SEGMENTATIONS`] 条路径物化成 [`Segmentation`]。
#[derive(Clone, Copy)]
struct Step {
    parent: u32,
    start: u32,
    len: u8,
    complete: bool,
    implied: Option<&'static str>,
    implied_separate: bool,
    syllables: u16,
    guessed_implied: u16,
    incomplete: u16,
    fuzzy: u16,
    rare: u16,
}

const ROOT_STEP: u32 = u32::MAX;

#[inline]
fn step_primary_key(step: &Step) -> (u16, u16, u16, u16, u16) {
    (
        step.syllables,
        step.guessed_implied,
        step.incomplete,
        step.fuzzy,
        step.rare,
    )
}

fn collect_step_lengths(nodes: &[Step], mut id: u32, buf: &mut [u8; 64]) -> usize {
    let mut count = 0usize;
    while id != ROOT_STEP && count < buf.len() {
        let step = nodes[id as usize];
        buf[count] = step.len;
        count += 1;
        id = step.parent;
    }
    count
}

fn cmp_step(nodes: &[Step], a_id: u32, b_id: u32) -> std::cmp::Ordering {
    if a_id == b_id {
        return std::cmp::Ordering::Equal;
    }
    let a = &nodes[a_id as usize];
    let b = &nodes[b_id as usize];
    let primary = step_primary_key(a).cmp(&step_primary_key(b));
    if primary != std::cmp::Ordering::Equal {
        return primary;
    }
    if usize::from(a.syllables) <= 64 {
        let mut la = [0u8; 64];
        let mut lb = [0u8; 64];
        let na = collect_step_lengths(nodes, a_id, &mut la);
        let nb = collect_step_lengths(nodes, b_id, &mut lb);
        let min = na.min(nb);
        for k in 0..min {
            let ord = lb[nb - 1 - k].cmp(&la[na - 1 - k]);
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        return na.cmp(&nb);
    }
    let mut la = Vec::with_capacity(usize::from(a.syllables));
    let mut cur = a_id;
    while cur != ROOT_STEP {
        la.push(nodes[cur as usize].len);
        cur = nodes[cur as usize].parent;
    }
    let mut lb = Vec::with_capacity(usize::from(b.syllables));
    let mut cur = b_id;
    while cur != ROOT_STEP {
        lb.push(nodes[cur as usize].len);
        cur = nodes[cur as usize].parent;
    }
    la.reverse();
    lb.reverse();
    for (&x, &y) in la.iter().zip(&lb) {
        let ord = y.cmp(&x);
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    la.len().cmp(&lb.len())
}

fn steps_equal(nodes: &[Step], mut a: u32, mut b: u32) -> bool {
    while a != b {
        if a == ROOT_STEP || b == ROOT_STEP {
            return false;
        }
        let sa = &nodes[a as usize];
        let sb = &nodes[b as usize];
        if sa.start != sb.start
            || sa.len != sb.len
            || sa.complete != sb.complete
            || sa.implied != sb.implied
            || sa.implied_separate != sb.implied_separate
        {
            return false;
        }
        a = sa.parent;
        b = sb.parent;
    }
    true
}

fn prune_steps(nodes: &[Step], bucket: &mut Vec<u32>) {
    if bucket.len() <= 1 {
        return;
    }
    bucket.sort_by(|&a, &b| cmp_step(nodes, a, b));
    bucket.dedup_by(|a, b| steps_equal(nodes, *a, *b));
    bucket.truncate(MAX_SEGMENTATIONS);
}

fn materialize_step(chunk: &str, nodes: &[Step], id: u32) -> Segmentation {
    if id == ROOT_STEP {
        return Segmentation {
            syllables: Vec::new(),
        };
    }
    let count = usize::from(nodes[id as usize].syllables);
    let mut chain = Vec::with_capacity(count);
    let mut cur = id;
    while cur != ROOT_STEP {
        chain.push(nodes[cur as usize]);
        cur = nodes[cur as usize].parent;
    }
    chain.reverse();
    let syllables = chain
        .into_iter()
        .map(|step| {
            let text = &chunk[step.start as usize..step.start as usize + usize::from(step.len)];
            match step.implied {
                Some(syllable) => Syllable::implied(text, syllable, step.implied_separate),
                None if step.complete => Syllable::complete(text),
                None => Syllable::partial(text),
            }
        })
        .collect();
    Segmentation { syllables }
}

/// 切分不含 `'` 的一段：按位置做动态规划，每个位置只保留最优的几种前缀切分。
/// `is_last` 是这一段是不是整串的最后一段：只有最后一段允许留一个残缺音节（`zho` → zhong / zhou）。
fn segment_chunk(chunk: &str, is_last: bool, extra: Option<&SyllableTrie>) -> Vec<Segmentation> {
    let allow_partial = is_last;
    let n = chunk.len();
    let mut nodes: Vec<Step> = Vec::with_capacity(n * 16);
    let mut best: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
    best[0].push(ROOT_STEP);
    let zero_initial = zero_initial_enabled();
    for start in 0..n {
        if best[start].is_empty() {
            continue;
        }
        prune_steps(&nodes, &mut best[start]);
        let rest = &chunk[start..];
        let matches = SYLLABLE_TRIE.matches(rest);
        // (长度, 是否完整音节, 是否模糊补充音节)
        let mut tokens: [(usize, bool, bool); 16] = [(0, false, false); 16];
        let mut token_count = 0usize;
        for len in matches.lengths() {
            tokens[token_count] = (len, true, false);
            token_count += 1;
        }
        if let Some(extra) = extra {
            for len in extra.matches(rest).lengths() {
                if !tokens[..token_count]
                    .iter()
                    .any(|&(l, complete, _)| l == len && complete)
                {
                    tokens[token_count] = (len, true, true);
                    token_count += 1;
                }
            }
        }
        for len in initial_lengths(rest) {
            if !tokens[..token_count]
                .iter()
                .any(|&(l, complete, _)| l == len && complete)
            {
                tokens[token_count] = (len, false, false);
                token_count += 1;
            }
        }
        // 零声母简拼：见上方注释
        if zero_initial {
            for (eaten, syllable) in zero_initial_syllables(rest) {
                if eaten == 1 && rest.len() <= 1 && is_last {
                    continue;
                }
                let typed = &rest[..eaten];
                if typed == syllable {
                    continue;
                }
                let separate = chunk.len() == 1;
                let rare = u16::from(matches!(eaten, 4 | 5) && RARE_SYLLABLES.contains(&typed));
                let guessed = u16::from(!separate);
                let base_count = best[start].len();
                for k in 0..base_count {
                    let parent = best[start][k];
                    let (syl, g_imp, inc, fuz, rar) = if parent == ROOT_STEP {
                        (0, 0, 0, 0, 0)
                    } else {
                        let p = &nodes[parent as usize];
                        (
                            p.syllables,
                            p.guessed_implied,
                            p.incomplete,
                            p.fuzzy,
                            p.rare,
                        )
                    };
                    let id = nodes.len() as u32;
                    nodes.push(Step {
                        parent,
                        start: start as u32,
                        len: eaten as u8,
                        complete: true,
                        implied: Some(syllable),
                        implied_separate: separate,
                        syllables: syl + 1,
                        guessed_implied: g_imp + guessed,
                        incomplete: inc,
                        fuzzy: fuz,
                        rare: rar + rare,
                    });
                    best[start + eaten].push(id);
                }
            }
        }
        // 整个剩余部分作为未打完的音节（`zho` → zhong / zhou …）。它本身是完整音节（含模糊音补充音节）或纯声母时已经在上面了。
        let rest_is_complete = tokens[..token_count]
            .iter()
            .any(|&(l, complete, _)| l == rest.len() && complete);
        if allow_partial
            && matches.whole_is_prefix
            && !rest_is_complete
            && !tokens[..token_count]
                .iter()
                .any(|&(l, complete, _)| l == rest.len() && !complete)
        {
            tokens[token_count] = (rest.len(), false, false);
            token_count += 1;
        }
        let base_count = best[start].len();
        for &(len, complete, fuzzy) in &tokens[..token_count] {
            let text = &rest[..len];
            let rare = u16::from(matches!(len, 4 | 5) && RARE_SYLLABLES.contains(&text));
            let inc_add = u16::from(!complete);
            let fuz_add = u16::from(fuzzy);
            let end = start + len;
            for k in 0..base_count {
                let parent = best[start][k];
                let (syl, g_imp, inc, fuz, rar) = if parent == ROOT_STEP {
                    (0, 0, 0, 0, 0)
                } else {
                    let p = &nodes[parent as usize];
                    (
                        p.syllables,
                        p.guessed_implied,
                        p.incomplete,
                        p.fuzzy,
                        p.rare,
                    )
                };
                let id = nodes.len() as u32;
                nodes.push(Step {
                    parent,
                    start: start as u32,
                    len: len as u8,
                    complete,
                    implied: None,
                    implied_separate: false,
                    syllables: syl + 1,
                    guessed_implied: g_imp,
                    incomplete: inc + inc_add,
                    fuzzy: fuz + fuz_add,
                    rare: rar + rare,
                });
                best[end].push(id);
            }
            if best[end].len() > MAX_SEGMENTATIONS * 2 {
                prune_steps(&nodes, &mut best[end]);
            }
        }
    }
    let mut final_ids = std::mem::take(&mut best[n]);
    prune_steps(&nodes, &mut final_ids);
    final_ids
        .into_iter()
        .map(|id| materialize_step(chunk, &nodes, id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(input: &str) -> Vec<String> {
        segment(input)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn greedy_segmentation_comes_first() {
        assert_eq!(joined("kaifa")[0], "kai fa");
        assert_eq!(joined("zhongwen")[0], "zhong wen");
    }

    #[test]
    fn rare_syllables_yield_to_common_ones() {
        assert_eq!(joined("biangeng")[0], "bian geng");
        assert!(joined("biangeng").contains(&"biang eng".to_owned()));
        assert_eq!(joined("biang")[0], "biang");
        assert_eq!(joined("fiao")[0], "fiao");
    }

    #[test]
    fn ambiguous_input_yields_multiple_segmentations() {
        let all = joined("xian");
        assert_eq!(all[0], "xian");
        assert!(all.contains(&"xi an".to_owned()));
    }

    #[test]
    fn v_stands_for_u_umlaut_after_jqxy_with_finals() {
        // #531：j/q/x/y 后 v 代 ü 的韵母系列要整体切成一个完整音节，
        // 不能像修复前那样拆成 jv+e。切分文本保留用户敲法（与 lue/lve 一致），
        // 查词时经 canonical_syllable 归一到主写法，故这里断言「不拆、无残片」。
        assert_eq!(joined("jve")[0], "jve");
        assert_eq!(joined("qve")[0], "qve");
        assert_eq!(joined("xve")[0], "xve");
        assert_eq!(joined("yve")[0], "yve");
        assert_eq!(joined("jvan")[0], "jvan");
        assert_eq!(joined("yvn")[0], "yvn");
        // 多音节边界：jve 后接 de 时不在 jv/e 之间错切
        assert_eq!(joined("jvede")[0], "jve de");
        // 整串可完整切分（无残片）
        assert!(is_fully_segmentable("jvexvejvan"));
    }

    #[test]
    fn apostrophe_forces_boundary() {
        let all = joined("xi'an");
        assert_eq!(all[0], "xi an");
        assert!(!all.iter().any(|s| s.starts_with("xian")));
    }

    #[test]
    fn trailing_partial_syllable_is_marked() {
        assert_eq!(joined("kaif")[0], "kai f…");
        assert_eq!(joined("zho")[0], "zho…");
    }

    #[test]
    fn initials_only_segment_as_abbreviations() {
        assert_eq!(joined("kf")[0], "k… f…");
        assert_eq!(joined("zhw")[0], "zh… w…");
        assert!(joined("zhw").contains(&"z… h… w…".to_owned()));
    }

    #[test]
    fn mixed_full_and_abbreviated_syllables() {
        assert_eq!(joined("kfa")[0], "k… fa");
        assert_eq!(joined("kaif")[0], "kai f…");
        assert_eq!(joined("srf")[0], "s… r… f…");
    }

    #[test]
    fn complete_segmentation_ranks_before_partial() {
        let all = segment("xia").unwrap();
        assert_eq!(all[0].syllables, [Syllable::complete("xia")]);
    }

    #[test]
    fn long_input_stays_bounded() {
        let all = segment("womenjintianxiawuqukaihuiba").unwrap();
        assert!(all.len() <= MAX_SEGMENTATIONS);
        assert_eq!(all[0].to_string(), "wo men jin tian xia wu qu kai hui ba");
    }

    /// 双拼解码后按 `'` 分成几十段，每段本身又有几种切法（`xian` 可是 xi+an、xian、xi+a+n）：
    /// 循环内不 prune 时笛卡尔积按 8×2^k 涨，40 段实测峰值 22.9 GB / 21 秒。这里只看箱子数与首选切分，
    /// 内存真爆了测试会 OOM 而不是断言失败。
    #[test]
    fn many_ambiguous_chunks_stay_bounded() {
        let all = segment(&vec!["xian"; 40].join("'")).unwrap();
        assert!(all.len() <= MAX_SEGMENTATIONS);
        assert_eq!(all[0].syllables.len(), 40, "{}", all[0]);
    }

    #[test]
    fn full_segmentability_agrees_with_segment() {
        for text in ["nihao", "zhongguo", "xian", "a", "kaifazhe"] {
            assert!(is_fully_segmentable(text), "{text}");
            assert_eq!(segment(text).unwrap()[0].incomplete_count(), 0, "{text}");
        }
        for text in ["", "nih", "kaif", "zhzh", "v", "nihoa"] {
            assert!(!is_fully_segmentable(text), "{text}");
        }
    }

    #[test]
    fn umlaut_spelling_follows_pinyin_orthography() {
        for (typed, shown) in [
            ("lv", "lü"),
            ("lve", "lüe"),
            ("lue", "lüe"),
            ("nv", "nü"),
            ("nue", "nüe"),
            ("LVe", "LÜe"),
            ("Lue", "Lüe"),
            ("lu", "lu"),
            ("luo", "luo"),
            ("nu", "nu"),
            ("jve", "jue"),
            ("qv", "qu"),
            ("jvan", "juan"),
            ("yvn", "yun"),
            ("QVe", "QUe"),
            ("que", "que"),
            ("xv", "xu"),
            ("ju", "ju"),
            ("l", "l"),
            ("v", "v"),
        ] {
            assert_eq!(umlaut_spelling(typed), shown, "{typed}");
        }
    }

    #[test]
    fn rejects_invalid_input() {
        assert_eq!(segment("").unwrap_err(), ParseError::Empty);
        assert_eq!(
            segment("kai1").unwrap_err(),
            ParseError::InvalidChar {
                position: 4,
                ch: '1'
            }
        );
        assert_eq!(segment("v").unwrap_err(), ParseError::NoSegmentation);
        assert_eq!(segment("kaiv").unwrap_err(), ParseError::NoSegmentation);
    }

    #[test]
    fn fuzzy_extra_trie_completes_virtual_syllables_without_evicting_standard() {
        let extra_list = crate::fuzzy::FuzzyRules::ALL.virtual_syllables();
        let extra = SyllableTrie::build(&extra_list);
        let joined_extra = |input: &str| -> Vec<String> {
            segment_with_extra(input, Some(&extra))
                .unwrap()
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        // 模糊补充音节完整切分，且不叠出同长的未打完前缀（`din…`）
        assert_eq!(joined_extra("zuangtai")[0], "zuang tai");
        assert!(joined_extra("zuangtai").contains(&"zu ang tai".to_owned()));
        assert_eq!(joined_extra("lenjing")[0], "len jing");
        assert_eq!(joined_extra("yidin")[0], "yi din");
        assert!(!joined_extra("yidin").contains(&"yi din…".to_owned()));
        assert_eq!(joined_extra("fui")[0], "fui");
        assert!(is_fully_segmentable_with_extra("lenjing", Some(&extra)));
        assert!(!is_fully_segmentable("lenjing"));
        // 同音节数时标准音节优先于模糊补充音节（`tuan gou` 先于 `tuang ou`）
        assert_eq!(joined_extra("tuangou")[0], "tuan gou");
        assert_eq!(joined_extra("yuangong")[0], "yuan gong");
        assert_eq!(joined_extra("xuangao")[0], "xuan gao");
        // 长句含多处模糊碰撞时，标准完整切分不会被挤出 MAX_SEGMENTATIONS
        let long = "riezhanzhengshiniawodefuairiexiniama";
        let segs = segment_with_extra(long, Some(&extra)).unwrap();
        assert!(segs.len() <= MAX_SEGMENTATIONS);
        let std_best = segment(long)
            .unwrap()
            .into_iter()
            .find(|s| s.incomplete_count() == 0)
            .unwrap();
        assert!(
            segs.contains(&std_best),
            "standard segmentation evicted: {segs:?}"
        );
    }
}
