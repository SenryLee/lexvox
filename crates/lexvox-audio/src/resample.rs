/// 流式多声道混单 + 线性重采样 + 定长帧切分器（输入任意采样率/声道 -> 输出 16 kHz 单声道定长帧）。
pub struct MonoResampler {
    in_rate: u32,
    channels: usize,
    out_rate: u32,
    frame_samples: usize,
    ratio: f64,
    phase: f64,
    prev_sample: f32,
    has_prev: bool,
    staging: Vec<f32>,
}

impl MonoResampler {
    pub fn new(in_rate: u32, channels: usize, out_rate: u32, frame_samples: usize) -> Self {
        let in_rate = in_rate.max(1);
        let out_rate = out_rate.max(1);
        let channels = channels.max(1);
        let frame_samples = frame_samples.max(1);
        Self {
            in_rate,
            channels,
            out_rate,
            frame_samples,
            ratio: f64::from(in_rate) / f64::from(out_rate),
            phase: 0.0,
            prev_sample: 0.0,
            has_prev: false,
            staging: Vec::with_capacity(frame_samples * 2),
        }
    }

    pub fn push_interleaved_f32(&mut self, data: &[f32], mut on_frame: impl FnMut(Vec<f32>)) {
        if self.channels == 1 {
            self.push_mono(data, &mut on_frame);
            return;
        }
        let inv = 1.0 / self.channels as f32;
        let mut mono = Vec::with_capacity(data.len() / self.channels);
        for frame in data.chunks_exact(self.channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push((sum * inv).clamp(-1.0, 1.0));
        }
        self.push_mono(&mono, &mut on_frame);
    }

    pub fn push_interleaved_i16(&mut self, data: &[i16], on_frame: impl FnMut(Vec<f32>)) {
        let f32s: Vec<f32> = data.iter().map(|&s| f32::from(s) / 32768.0).collect();
        self.push_interleaved_f32(&f32s, on_frame);
    }

    pub fn push_interleaved_u16(&mut self, data: &[u16], on_frame: impl FnMut(Vec<f32>)) {
        let f32s: Vec<f32> = data
            .iter()
            .map(|&s| (f32::from(s) - 32768.0) / 32768.0)
            .collect();
        self.push_interleaved_f32(&f32s, on_frame);
    }

    pub fn push_interleaved_i32(&mut self, data: &[i32], on_frame: impl FnMut(Vec<f32>)) {
        let f32s: Vec<f32> = data
            .iter()
            .map(|&s| (s as f64 / 2_147_483_648.0) as f32)
            .collect();
        self.push_interleaved_f32(&f32s, on_frame);
    }

    pub fn flush_remainder(&mut self) -> Option<Vec<f32>> {
        if self.staging.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.staging))
        }
    }

    fn push_mono(&mut self, mono: &[f32], on_frame: &mut impl FnMut(Vec<f32>)) {
        if mono.is_empty() {
            return;
        }
        if self.in_rate == self.out_rate {
            for &s in mono {
                self.staging.push(s.clamp(-1.0, 1.0));
                if self.staging.len() >= self.frame_samples {
                    let frame = self.staging.drain(..self.frame_samples).collect();
                    on_frame(frame);
                }
            }
            return;
        }

        // 线性插值重采样，保留跨块相位与上一个样本以避免边界爆音。
        let n = mono.len();
        let mut pos = self.phase;
        while pos < n as f64 {
            let idx = pos.floor() as isize;
            let frac = (pos - idx as f64) as f32;
            let s0 = if idx < 0 {
                if self.has_prev {
                    self.prev_sample
                } else {
                    mono[0]
                }
            } else {
                mono[idx as usize]
            };
            let s1 = if idx + 1 < n as isize {
                mono[(idx + 1).max(0) as usize]
            } else {
                s0
            };
            let sample = (s0 + (s1 - s0) * frac).clamp(-1.0, 1.0);
            self.staging.push(sample);
            if self.staging.len() >= self.frame_samples {
                let frame = self.staging.drain(..self.frame_samples).collect();
                on_frame(frame);
            }
            pos += self.ratio;
        }
        self.phase = pos - n as f64;
        self.prev_sample = mono[n - 1];
        self.has_prev = true;
    }
}
