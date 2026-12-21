use std::path::Path;

use qingjian_format::{
    Container, FLAG_KEYS_CANONICAL, FormatError, Kind, Metadata, Table, Text, Writer,
};
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout};

use crate::error::DictionaryError;
use crate::matching::Match;
use crate::pattern::canonical_syllable;
use crate::tones::{self, SPILLED, Spill, Tones, split_tone};

use self::readings::Readings;
use self::stats::{STAT_TAG, Stats};

mod export;
mod lookup;
mod readings;
mod stats;

/// 收窄到多小的区间就改成逐键比对。
const LINEAR_SCAN_LIMIT: usize = 48;

/// `.qj` 里的分节：词文本 arena、拼音键 arena、键索引、词目。
const TEXT_TAG: [u8; 4] = *b"TEXT";
const KEYS_TAG: [u8; 4] = *b"KEYS";
const INDEX_TAG: [u8; 4] = *b"INDX";
const SLOTS_TAG: [u8; 4] = *b"SLOT";

/// 五个音节以上的词的声调：溢出表与声调 arena。没有长词带声调的词库（以及带声调之前的旧文件）没有这两节。
const SPILL_TAG: [u8; 4] = *b"TSPL";
const TONES_TAG: [u8; 4] = *b"TONE";

/// 一条词目：词文本在 arena 里的位置、词频与声调。12 字节、无填充，原样落盘。
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(C)]
struct Slot {
    /// 在 `Dictionary::texts` 里的字节偏移。
    text_start: u32,

    /// 静态词频。
    frequency: u32,

    /// 字节长度。
    text_len: u16,

    /// 逐音节声调，见 [`tones`] 模块；带声调之前的文件里全零，就是不知道。
    tones: u16,
}

/// 一个拼音键（如 `kai fa`）及其下的词目范围。16 字节、无填充，原样落盘。
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(C)]
struct KeyIndex {
    /// 在 `Dictionary::keys` 里的字节偏移。
    key_start: u32,

    /// 在 `Dictionary::slots` 里的起始下标。
    first_slot: u32,

    /// 词目个数（同音词）。
    slot_count: u32,

    /// 字节长度。
    key_len: u16,

    /// 对齐用，全零。
    reserved: u16,
}

/// 解析阶段的临时行，排序后才归并成 `KeyIndex` + `Slot`。声调在另一个缓冲里，`slot.tones` 到归并时才填。
#[derive(Debug, Clone, Copy)]
struct Row {
    key_start: u32,
    key_len: u16,
    tone_start: u32,
    slot: Slot,
}

/// 内存词库。从 TSV 解析时四段数据是自己的，从 `.qj` 打开时是映射文件里的，查询代码不区分。
#[derive(Debug, Default)]
pub struct Dictionary {
    /// 所有词文本首尾相接。
    texts: Text,

    /// 所有拼音键首尾相接（同音词共用一个键）。
    keys: Text,

    /// 按键的字节序升序排列。
    index: Table<KeyIndex>,

    /// 与 `index` 同序；同一个键下按词频降序。
    slots: Table<Slot>,

    /// 长词声调的溢出表，按词目下标升序。
    spills: Table<Spill>,

    /// 溢出表指向的声调，每个音节一个 `0`–`5`。
    spilled: Text,

    /// 全部词频之和，整句转换把词频归一化成概率时用。
    total_frequency: u64,

    /// `.qj` 里的来历（名称、许可证、署名）；TSV 解析的没有。
    metadata: Option<Metadata>,

    /// 补充词库（通用大词库）：命中带上 [`Match::secondary`]，排序与整句里低主词库一档。不落盘，由装配方标。
    secondary: bool,

    /// 只出单字：多音节的键查词时跳过。用户在设置里关掉基础词库时由装配方标，单字仍要靠它出。不落盘。
    chars_only: bool,

    /// 多音字全部读音的词频之和。`.qj` 里有 `STAT` 分节时直接从里面读，没有（0.4.0 及更早的文件）
    /// 就从单音节的键算一遍。
    readings: Readings,

    /// 首 1 / 首 2 字节（`'a'..='z'` × (`' '` | `'a'..='z'`)）的键区间索引，查询入口 O(1) 收窄。
    prefix_buckets: PrefixBuckets,
}

/// 按首 1 / 首 2 字节预建的键区间表（约 6 KB）：每次查询不必从百万键全局二分起跳。
#[derive(Debug, Default)]
struct PrefixBuckets {
    one: [(u32, u32); 26],
    two: Vec<(u32, u32)>,
}

impl PrefixBuckets {
    fn build(dict: &Dictionary) -> Self {
        let len = dict.index.len();
        if len == 0 {
            return Self::default();
        }
        let mut one = [(0u32, 0u32); 26];
        let mut two = vec![(0u32, 0u32); 26 * 27];
        for (i, slot) in one.iter_mut().enumerate() {
            let b0 = b'a' + i as u8;
            let p1 = [b0];
            let s1 = std::str::from_utf8(&p1).unwrap();
            let r1 = dict.prefix_range(s1, 0..len);
            *slot = (r1.start as u32, r1.end as u32);
            if r1.is_empty() {
                continue;
            }
            for j in 0..27usize {
                let b1 = if j == 0 { b' ' } else { b'a' + (j - 1) as u8 };
                let p2 = [b0, b1];
                let s2 = std::str::from_utf8(&p2).unwrap();
                let r2 = dict.prefix_range(s2, r1.clone());
                two[i * 27 + j] = (r2.start as u32, r2.end as u32);
            }
        }
        Self { one, two }
    }

    #[inline]
    pub(super) fn range_for(&self, prefix: &str, full_len: usize) -> std::ops::Range<usize> {
        if self.two.is_empty() {
            return 0..full_len;
        }
        let bytes = prefix.as_bytes();
        let Some(&b0) = bytes.first() else {
            return 0..full_len;
        };
        if !b0.is_ascii_lowercase() {
            return 0..full_len;
        }
        let i = (b0 - b'a') as usize;
        if let Some(&b1) = bytes.get(1) {
            let j = if b1 == b' ' {
                Some(0)
            } else if b1.is_ascii_lowercase() {
                Some((b1 - b'a') as usize + 1)
            } else {
                None
            };
            if let Some(j) = j {
                let (s, e) = self.two[i * 27 + j];
                return s as usize..e as usize;
            }
        }
        let (s, e) = self.one[i];
        s as usize..e as usize
    }
}

impl Dictionary {
    pub fn parse(source: &str) -> Result<Self, DictionaryError> {
        // 记事本存的「UTF-8 带 BOM」：`trim` 不去 U+FEFF，第一个词会带着它上屏
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let mut texts = String::new();
        let mut keys = String::new();
        let mut tones: Vec<u8> = Vec::new();
        let mut rows: Vec<Row> = Vec::new();
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index + 1;
            let mut fields = line.split('\t');
            let text = fields
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(DictionaryError::Line {
                    line: number,
                    reason: "missing word",
                })?;
            let pinyin = fields
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(DictionaryError::Line {
                    line: number,
                    reason: "missing pinyin",
                })?;
            let frequency = fields
                .next()
                .map(|s| s.trim().parse::<u32>())
                .transpose()
                .map_err(|_| DictionaryError::Line {
                    line: number,
                    reason: "frequency is not a non-negative integer",
                })?
                .unwrap_or(1);
            let text_len = u16::try_from(text.len()).map_err(|_| DictionaryError::Line {
                line: number,
                reason: "word too long",
            })?;
            let key_len = u16::try_from(pinyin.len()).map_err(|_| DictionaryError::Line {
                line: number,
                reason: "pinyin too long",
            })?;
            rows.push(Row {
                key_start: keys.len() as u32,
                key_len,
                tone_start: tones.len() as u32,
                slot: Slot {
                    text_start: texts.len() as u32,
                    frequency,
                    text_len,
                    tones: 0,
                },
            });
            texts.push_str(text);
            // 规范化：音节之间恰好一个空格，数字声调拿出来另存（`ni3 hao3` 与 `ni hao` 是同一个键）
            let mut first = true;
            for syllable in pinyin.split_whitespace() {
                if !first {
                    keys.push(' ');
                }
                let (bare, tone) = split_tone(syllable);
                keys.push_str(canonical_syllable(bare));
                tones.push(tone);
                first = false;
            }
            let last = rows.last_mut().unwrap();
            last.key_len = (keys.len() as u32 - last.key_start) as u16;
        }
        Ok(Self::assemble(texts, keys, rows, &tones))
    }

    /// 按键排序、同键归并。`tones` 是每行从 `tone_start` 起、按键的音节数逐个排的声调。
    fn assemble(texts: String, keys: String, mut rows: Vec<Row>, tones: &[u8]) -> Self {
        let key_of = |row: &Row| {
            &keys[row.key_start as usize..row.key_start as usize + row.key_len as usize]
        };
        rows.sort_by(|a, b| {
            key_of(a)
                .cmp(key_of(b))
                .then_with(|| b.slot.frequency.cmp(&a.slot.frequency))
        });
        let mut index: Vec<KeyIndex> = Vec::new();
        let mut slots: Vec<Slot> = Vec::with_capacity(rows.len());
        let mut spills: Vec<Spill> = Vec::new();
        let mut spilled = String::new();
        for row in &rows {
            match index.last_mut() {
                Some(last)
                    if key_of(row)
                        == &keys[last.key_start as usize
                            ..last.key_start as usize + last.key_len as usize] =>
                {
                    last.slot_count += 1;
                }
                _ => index.push(KeyIndex {
                    key_start: row.key_start,
                    first_slot: slots.len() as u32,
                    slot_count: 1,
                    key_len: row.key_len,
                    reserved: 0,
                }),
            }
            let start = row.tone_start as usize;
            let count = key_of(row).split(' ').count();
            let row_tones = &tones[start..start + count];
            let packed = tones::pack(row_tones);
            if packed == SPILLED {
                spills.push(Spill {
                    slot: slots.len() as u32,
                    start: spilled.len() as u32,
                    len: count as u16,
                    reserved: 0,
                });
                spilled.extend(row_tones.iter().map(|&t| char::from(b'0' + t)));
            }
            slots.push(Slot {
                tones: packed,
                ..row.slot
            });
        }
        let total_frequency = slots.iter().map(|s| u64::from(s.frequency)).sum();
        tracing::debug!(entries = slots.len(), keys = index.len(), "词库加载完成");
        Self {
            texts: Text::Owned(texts),
            keys: Text::Owned(keys),
            index: Table::Owned(index),
            slots: Table::Owned(slots),
            spills: Table::Owned(spills),
            spilled: Text::Owned(spilled),
            total_frequency,
            metadata: None,
            secondary: false,
            chars_only: false,
            readings: Readings::default(),
            prefix_buckets: PrefixBuckets::default(),
        }
        .with_readings()
    }

    /// 按文件内容选加载方式：`.qj` 容器直接映射，否则当 TSV 解析。
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, DictionaryError> {
        let path = path.as_ref();
        if Container::is_qj(path) {
            Self::open_qj(path)
        } else {
            Self::parse(&std::fs::read_to_string(path)?)
        }
    }

    /// 打开 `.qj` 词库：映射四个分节，逐条校验偏移落在 arena 内且在字符边界上（坏文件报错而不是查询时 panic）。
    ///
    /// 派生统计（总词频、多音字读音和）与"键是否旧格式"都优先看文件里的记号；老文件没有记号时
    /// 才按原样扫全库，行为和以前一致。
    pub fn open_qj(path: &Path) -> Result<Self, DictionaryError> {
        let container = Container::open(path, Kind::Dictionary)?;
        let index: Table<KeyIndex> = container.table(INDEX_TAG)?;
        let slots: Table<Slot> = container.table(SLOTS_TAG)?;
        let texts = container.text(TEXT_TAG)?;
        let keys = container.text(KEYS_TAG)?;
        let (spills, spilled) = match container.table::<Spill>(SPILL_TAG) {
            Ok(spills) => (spills, container.text(TONES_TAG)?),
            Err(FormatError::MissingSection(_)) => (Table::default(), Text::default()),
            Err(error) => return Err(error.into()),
        };
        let stats = match container.bytes(STAT_TAG) {
            Ok(bytes) => Some(Stats::decode(bytes)?),
            Err(FormatError::MissingSection(_)) => None,
            Err(error) => return Err(error.into()),
        };
        let canonical_keys = container.flags() & FLAG_KEYS_CANONICAL != 0;
        let mut previous = None;
        for spill in spills.iter() {
            let start = spill.start as usize;
            if spilled.get(start..start + usize::from(spill.len)).is_none()
                || spill.slot as usize >= slots.len()
                || previous.is_some_and(|slot| slot >= spill.slot)
            {
                return Err(DictionaryError::Corrupt("tone spill out of order or range"));
            }
            previous = Some(spill.slot);
        }
        let (added_frequency, has_legacy_keys, built_readings) = validate_and_scan_tables(
            &texts,
            &slots,
            &keys,
            &index,
            stats.is_none(),
            !canonical_keys,
        )?;
        let mut total_frequency = stats.as_ref().map_or(0, |stats| stats.total_frequency);
        total_frequency += added_frequency;
        if has_legacy_keys {
            let metadata = container.metadata().clone();
            let mut owned_keys = String::with_capacity(keys.len());
            let mut owned_tones = Vec::new();
            let mut rows = Vec::with_capacity(slots.len());
            for entry in index.iter() {
                let start = entry.key_start as usize;
                let key = &keys[start..start + usize::from(entry.key_len)];
                let key_start = owned_keys.len() as u32;
                for (position, syllable) in key.split(' ').enumerate() {
                    if position > 0 {
                        owned_keys.push(' ');
                    }
                    owned_keys.push_str(canonical_syllable(syllable));
                }
                let key_len = (owned_keys.len() as u32 - key_start) as u16;
                let count = key.split(' ').count();
                let first = entry.first_slot as usize;
                for (i, slot) in slots[first..first + entry.slot_count as usize]
                    .iter()
                    .enumerate()
                {
                    let tone_start = owned_tones.len() as u32;
                    let slot_tones = slot_tones(&spills, &spilled, first + i, slot);
                    owned_tones.extend((0..count).map(|i| slot_tones.get(i)));
                    rows.push(Row {
                        key_start,
                        key_len,
                        tone_start,
                        slot: *slot,
                    });
                }
            }
            let mut dictionary = Self::assemble(texts.to_string(), owned_keys, rows, &owned_tones);
            dictionary.metadata = Some(metadata);
            tracing::debug!(
                entries = dictionary.slots.len(),
                keys = dictionary.index.len(),
                "旧词库键已规范化"
            );
            return Ok(dictionary);
        }
        tracing::debug!(
            entries = slots.len(),
            keys = index.len(),
            name = %container.metadata().name,
            "词库已映射"
        );
        let mut dictionary = Self {
            texts,
            keys,
            index,
            slots,
            spills,
            spilled,
            total_frequency,
            metadata: Some(container.metadata().clone()),
            secondary: false,
            chars_only: false,
            readings: Readings::default(),
            prefix_buckets: PrefixBuckets::default(),
        };
        dictionary.readings = match (stats, built_readings) {
            (Some(stats), _) => stats.readings,
            (None, Some(readings)) => readings,
            (None, None) => Readings::build(&dictionary),
        };
        dictionary.prefix_buckets = PrefixBuckets::build(&dictionary);
        Ok(dictionary)
    }

    fn with_readings(mut self) -> Self {
        self.readings = Readings::build(&self);
        self.prefix_buckets = PrefixBuckets::build(&self);
        self
    }

    /// 键里有没有旧式写法（`lue`/`nue` 这类没归一到 `lve`/`nve` 的拼音）。写库时据此决定要不要打「键已规范化」标志。
    fn has_legacy_keys(&self) -> bool {
        self.index.iter().any(|entry| {
            let start = entry.key_start as usize;
            self.keys[start..start + usize::from(entry.key_len)]
                .split(' ')
                .any(|syllable| canonical_syllable(syllable) != syllable)
        })
    }

    /// 写成 `.qj`：内存里的四段原样落盘。`metadata.entries` 会填成词条数。
    pub fn write_qj(&self, path: &Path, metadata: &Metadata) -> Result<(), DictionaryError> {
        let metadata = Metadata {
            entries: self.slots.len() as u64,
            ..metadata.clone()
        };
        // 手工拼出来的词库可能还没算过读音和；落盘的值必须和"打开时自己算"的结果一致。
        let computed;
        let readings = if self.readings.is_empty() && !self.index.is_empty() {
            computed = Readings::build(self);
            &computed
        } else {
            &self.readings
        };
        let mut writer = Writer::new(Kind::Dictionary, &metadata)?
            .section(TEXT_TAG, self.texts.as_bytes())
            .section(KEYS_TAG, self.keys.as_bytes())
            .section(INDEX_TAG, self.index.as_bytes())
            .section(SLOTS_TAG, self.slots.as_bytes())
            .section(STAT_TAG, &Stats::encode(self.total_frequency, readings));
        if !self.has_legacy_keys() {
            writer = writer.flag(FLAG_KEYS_CANONICAL);
        }
        if !self.spills.is_empty() {
            writer = writer
                .section(SPILL_TAG, self.spills.as_bytes())
                .section(TONES_TAG, self.spilled.as_bytes());
        }
        writer.write_to(path)?;
        Ok(())
    }

    /// 标成补充词库，见 [`Match::secondary`]。
    pub fn set_secondary(&mut self, secondary: bool) {
        self.secondary = secondary;
    }

    pub fn is_secondary(&self) -> bool {
        self.secondary
    }

    /// 只出单字，见 `chars_only` 字段。
    pub fn set_chars_only(&mut self, chars_only: bool) {
        self.chars_only = chars_only;
    }

    pub fn is_chars_only(&self) -> bool {
        self.chars_only
    }

    /// `.qj` 里的来历；TSV 解析的返回 `None`。
    pub fn metadata(&self) -> Option<&Metadata> {
        self.metadata.as_ref()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// 全部词频之和。
    pub fn total_frequency(&self) -> u64 {
        self.total_frequency
    }

    /// 全部词目，按拼音键的字节序、同一个键下按词频降序。给反查（汉字 → 读音）建索引用。
    pub fn entries(&self) -> impl Iterator<Item = Match<'_>> + '_ {
        self.index.iter().flat_map(move |entry| {
            let key = self.key(entry);
            let range =
                entry.first_slot as usize..entry.first_slot as usize + entry.slot_count as usize;
            range.map(move |position| {
                let slot = &self.slots[position];
                Match {
                    text: self.text(slot),
                    pinyin: key,
                    frequency: slot.frequency,
                    reading_total: self.reading_total(key, self.text(slot)),
                    tones: self.tones(position, slot),
                    secondary: self.secondary,
                    exact: true,
                }
            })
        })
    }

    fn key(&self, entry: &KeyIndex) -> &str {
        &self.keys[entry.key_start as usize..entry.key_start as usize + entry.key_len as usize]
    }

    fn text(&self, slot: &Slot) -> &str {
        &self.texts[slot.text_start as usize..slot.text_start as usize + slot.text_len as usize]
    }

    /// 单音节的键才可能是多音字，多音节的不查表（单字母简拼一查几万条）。
    fn reading_total(&self, key: &str, text: &str) -> u32 {
        if key.contains(' ') {
            0
        } else {
            self.readings.total(text)
        }
    }

    fn tones(&self, position: usize, slot: &Slot) -> Tones<'_> {
        slot_tones(&self.spills, &self.spilled, position, slot)
    }
}

/// 两张表条目数之和超过这个值才并行校验：小词库开线程比省下的还贵。
const PARALLEL_VALIDATE_MIN_ENTRIES: usize = 200_000;

/// 校验词目与键索引的偏移都落在各自的 arena / 表内，同时融合统计总词频、检测旧式拼音键与多音字读音和。
///
/// 大词库把 `SLOT` 与 `INDX` 拆到多核并发执行：
/// - `canonical_keys` 已置位且 `KEYS` 为纯 ASCII 时，`validate_index` 只做整数边界比较、免百万次随机访存 `KEYS`；
/// - 老词库（未置位 `canonical_keys` / 无 `STAT`）在同一遍并行遍历 `INDX` 中零 `split(' ')` 检测旧式音节，
///   并跳过无 `text_len <= 4` 词目的键顺手统计多音字读音和，省掉额外两遍单线程全库扫描。
fn validate_and_scan_tables(
    texts: &Text,
    slots: &Table<Slot>,
    keys: &Text,
    index: &Table<KeyIndex>,
    need_stats: bool,
    check_legacy: bool,
) -> Result<(u64, bool, Option<Readings>), DictionaryError> {
    let slots_len = slots.len();
    if slots_len + index.len() < PARALLEL_VALIDATE_MIN_ENTRIES {
        let total = validate_slots(texts, slots, need_stats)?;
        let keys_ascii = !check_legacy && keys.is_ascii();
        let (has_legacy, _) = validate_index_chunk(
            texts,
            slots,
            keys,
            index,
            slots_len,
            keys_ascii,
            check_legacy,
            false,
        )?;
        return Ok((total, has_legacy, None));
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let keys_ascii = !check_legacy && is_ascii_parallel(keys.as_bytes(), workers);
    let slot_workers = if keys_ascii && !need_stats {
        workers.saturating_sub(1).max(1)
    } else {
        (workers / 2).max(1)
    };
    let index_workers = if keys_ascii && !need_stats {
        1
    } else {
        workers.saturating_sub(slot_workers).max(1)
    };
    let slot_chunk = slots_len.div_ceil(slot_workers);
    let index_chunk = index.len().div_ceil(index_workers);
    std::thread::scope(|scope| {
        let mut slot_handles = Vec::with_capacity(slot_workers);
        let mut slot_chunks = slots.chunks(slot_chunk.max(1));
        let first_slot_chunk = slot_chunks.next().unwrap_or(&[]);
        for chunk in slot_chunks {
            slot_handles.push(scope.spawn(move || validate_slots(texts, chunk, need_stats)));
        }
        let mut index_handles = Vec::with_capacity(index_workers);
        for chunk in index.chunks(index_chunk.max(1)) {
            index_handles.push(scope.spawn(move || {
                validate_index_chunk(
                    texts,
                    slots,
                    keys,
                    chunk,
                    slots_len,
                    keys_ascii,
                    check_legacy,
                    need_stats,
                )
            }));
        }
        // 报错优先级与串行一致：先 slot（按片序），再 index（按片序）。
        let mut total = validate_slots(texts, first_slot_chunk, need_stats)?;
        for handle in slot_handles {
            total += joined(handle)?;
        }
        let mut has_legacy = false;
        let mut reading_shards = Vec::with_capacity(index_workers);
        for handle in index_handles {
            let (legacy, shard) = joined(handle)?;
            has_legacy |= legacy;
            if let Some(shard) = shard {
                reading_shards.push(shard);
            }
        }
        let readings = need_stats.then(|| Readings::merge_shards(reading_shards));
        Ok((total, has_legacy, readings))
    })
}

fn is_ascii_parallel(bytes: &[u8], workers: usize) -> bool {
    if bytes.len() < 1_000_000 || workers <= 1 {
        return bytes.is_ascii();
    }
    let chunk = bytes.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        let mut chunks = bytes.chunks(chunk.max(1));
        let first = chunks.next().unwrap_or(&[]);
        for slice in chunks {
            handles.push(scope.spawn(move || slice.is_ascii()));
        }
        let mut ok = first.is_ascii();
        for handle in handles {
            ok &= joined(handle);
        }
        ok
    })
}

/// 零 `split(' ')` 检测单个规范化前的拼音键字节串是否含 `canonical_syllable` 需改写的旧式音节
///（`lue`/`nue` 或 `jv*`/`qv*`/`xv*`/`yv*`），严格按空格或串首尾边界判定，无假阳性与假阴性。
#[inline]
fn has_legacy_key_bytes(key: &[u8]) -> bool {
    let len = key.len();
    let mut i = 1;
    while i < len {
        let b = key[i];
        if b == b'v' {
            if matches!(key[i - 1], b'j' | b'q' | b'x' | b'y') && (i == 1 || key[i - 2] == b' ') {
                let start = i - 1;
                let end = key[start..]
                    .iter()
                    .position(|&c| c == b' ')
                    .map_or(len, |p| start + p);
                if let Ok(s) = std::str::from_utf8(&key[start..end])
                    && canonical_syllable(s) != s
                {
                    return true;
                }
            }
        } else if b == b'u'
            && i + 1 < len
            && key[i + 1] == b'e'
            && matches!(key[i - 1], b'l' | b'n')
            && (i == 1 || key[i - 2] == b' ')
            && (i + 2 == len || key[i + 2] == b' ')
        {
            return true;
        }
        i += 1;
    }
    false
}

/// 等一个 scoped 线程；它 panic 就把原样的栈抛回调用方，不吞。
fn joined<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    match handle.join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// 每个词目的文本区间必须落在 `TEXT` 里。`sum_frequency` 只有老词库（没有 `STAT`）才需要。
fn validate_slots(
    texts: &Text,
    slots: &[Slot],
    sum_frequency: bool,
) -> Result<u64, DictionaryError> {
    let mut total = 0;
    for slot in slots {
        let start = slot.text_start as usize;
        if texts
            .get(start..start + usize::from(slot.text_len))
            .is_none()
        {
            return Err(DictionaryError::Corrupt(
                "slot points outside the text arena",
            ));
        }
        if sum_frequency {
            total += u64::from(slot.frequency);
        }
    }
    Ok(total)
}

/// 单片多音字读音统计：`字 → (词频和, 读音数)`。
type ReadingShard<'a> = std::collections::HashMap<&'a str, (u32, u32)>;

/// 校验一片键索引的偏移与词目范围；按需在同一遍里检测旧式键与统计单音节单字读音和。
#[allow(clippy::too_many_arguments)]
fn validate_index_chunk<'a>(
    texts: &'a Text,
    slots: &[Slot],
    keys: &Text,
    index: &[KeyIndex],
    slots_len: usize,
    keys_ascii: bool,
    check_legacy: bool,
    collect_readings: bool,
) -> Result<(bool, Option<ReadingShard<'a>>), DictionaryError> {
    let keys_len = keys.len();
    let mut has_legacy = false;
    let mut seen: Option<ReadingShard<'a>> = collect_readings.then(std::collections::HashMap::new);
    for entry in index {
        let start = entry.key_start as usize;
        let end = start + usize::from(entry.key_len);
        let key_str = if keys_ascii {
            if end > keys_len {
                return Err(DictionaryError::Corrupt("key points outside the key arena"));
            }
            None
        } else {
            let Some(s) = keys.get(start..end) else {
                return Err(DictionaryError::Corrupt("key points outside the key arena"));
            };
            Some(s)
        };
        let first = entry.first_slot as usize;
        let slot_end = first + entry.slot_count as usize;
        if slot_end > slots_len {
            return Err(DictionaryError::Corrupt(
                "key points outside the slot table",
            ));
        }
        if check_legacy && !has_legacy {
            let key_bytes = match key_str {
                Some(s) => s.as_bytes(),
                None => &keys.as_bytes()[start..end],
            };
            if has_legacy_key_bytes(key_bytes) {
                has_legacy = true;
            }
        }
        if let Some(seen) = seen.as_mut() {
            let group = &slots[first..slot_end];
            if group.iter().any(|slot| slot.text_len <= 4) {
                let key_bytes = match key_str {
                    Some(s) => s.as_bytes(),
                    None => &keys.as_bytes()[start..end],
                };
                if !key_bytes.contains(&b' ') {
                    for slot in group {
                        if slot.text_len > 4 {
                            continue;
                        }
                        let ts = slot.text_start as usize;
                        let Some(text) = texts.get(ts..ts + usize::from(slot.text_len)) else {
                            continue;
                        };
                        if text.chars().nth(1).is_some() {
                            continue;
                        }
                        let (total, readings) = seen.entry(text).or_default();
                        *total = total.saturating_add(slot.frequency);
                        *readings += 1;
                    }
                }
            }
        }
    }
    Ok((has_legacy, seen))
}

/// 第 `position` 条词目的声调：压在词目里的直接解开，溢出的到溢出表里二分找。
fn slot_tones<'a>(spills: &[Spill], spilled: &'a str, position: usize, slot: &Slot) -> Tones<'a> {
    if slot.tones & SPILLED == 0 {
        return Tones::packed(slot.tones);
    }
    spills
        .binary_search_by_key(&(position as u32), |spill| spill.slot)
        .ok()
        .and_then(|i| {
            let spill = &spills[i];
            let start = spill.start as usize;
            spilled
                .as_bytes()
                .get(start..start + usize::from(spill.len))
        })
        .map_or_else(Tones::default, Tones::spilled)
}

#[cfg(test)]
mod tests;
