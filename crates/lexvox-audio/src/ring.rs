use crate::{DEFAULT_RING_SECONDS, TARGET_SAMPLE_RATE};

/// 固定容量环形音频缓冲（spec §3.2 / §8.3：常驻 RAM 仅保留最近 N 秒，杜绝内存随录音时长线性增长）。
#[derive(Clone, Debug)]
pub struct AudioRingBuffer {
    buf: Vec<f32>,
    head: usize,
    len: usize,
    overwritten: u64,
}

impl AudioRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: vec![0.0; capacity.max(1)],
            head: 0,
            len: 0,
            overwritten: 0,
        }
    }

    /// 默认 10 秒 16 kHz 单声道环形缓冲（160,000 样本，约 625 KiB）。
    pub fn default_10s() -> Self {
        Self::new(TARGET_SAMPLE_RATE as usize * DEFAULT_RING_SECONDS)
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn overwritten_samples(&self) -> u64 {
        self.overwritten
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
        self.overwritten = 0;
    }

    pub fn push_slice(&mut self, samples: &[f32]) {
        let cap = self.buf.len();
        for &s in samples {
            self.buf[self.head] = s;
            self.head = (self.head + 1) % cap;
            if self.len < cap {
                self.len += 1;
            } else {
                self.overwritten += 1;
            }
        }
    }

    /// 复制最近 `max_samples` 个样本（按时间顺序排列）。
    pub fn snapshot_last(&self, max_samples: usize) -> Vec<f32> {
        let take = max_samples.min(self.len);
        if take == 0 {
            return Vec::new();
        }
        let cap = self.buf.len();
        let start = (self.head + cap - take) % cap;
        let mut out = Vec::with_capacity(take);
        let first_part = (cap - start).min(take);
        out.extend_from_slice(&self.buf[start..start + first_part]);
        if first_part < take {
            out.extend_from_slice(&self.buf[..take - first_part]);
        }
        out
    }
}
