//! LexVox 法律词表、32 短语解码偏置与后处理纠错润色（spec §6、§7）。
//!
//! 职责划分：
//! - [`corpus`]：加载编译后的 `chinese-legal-terms` 23,762 词（17 板块，CC BY 4.0）并叠加法定用语规范层；
//! - [`phonetic`]：基于 `pinyin` crate（MIT）的普通话全拼/带调/多音字与近音归一化索引；
//! - [`bias`]：TinyASR 第①层 32 短语分层偏置选取器（用户词 → 当前选中板块 → 综合法律词，严守 `MAX_PHRASES=32`）；
//! - [`numbers`]：法律条号数字还原（「第356条」→「第三百五十六条」）与 spec §5.3/§7.3 边界护栏；
//! - [`processor`]：第③层同音/近音纠错 + §6.6 英文专名别名层 + 规则润色 + 审计四文本前序三文本输出。

pub mod bias;
pub mod corpus;
pub mod numbers;
pub mod phonetic;
pub mod processor;

pub use bias::{BiasSelection, MAX_TINYASR_BIAS_PHRASES, select_bias_phrases};
pub use corpus::{
    LEXICON_LICENSE, LEXICON_SOURCE_COMMIT, LEXICON_SOURCE_URL, LEXICON_VERSION, LegalLexicon,
    LexiconStats,
};
pub use processor::{PostProcessResult, PostProcessor};
