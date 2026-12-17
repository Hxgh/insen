#[derive(Default)]
pub struct ImaAdpcmDecoder {
    predictor: i32,
    step_index: usize,
}

impl ImaAdpcmDecoder {
    pub fn reset(&mut self, predictor: i16, step_index: u8) {
        self.predictor = i32::from(predictor);
        self.step_index = usize::from(step_index).min(88);
    }

    // RC001 and RC003 always send the high nibble first.
    pub fn decode(&mut self, data: &[u8], gain_percent: u16, out: &mut Vec<f32>) {
        let scale = f32::from(gain_percent) / (100.0 * 32768.0);
        out.reserve(data.len() * 2);
        for &byte in data {
            for nibble in [byte >> 4, byte & 15] {
                let sample = f32::from(self.decode_nibble(nibble));
                out.push((sample * scale).clamp(-1.0, 1.0));
            }
        }
    }

    fn decode_nibble(&mut self, nibble: u8) -> i16 {
        let step = STEP_TABLE[self.step_index];
        let mut difference = step >> 3;
        if nibble & 1 != 0 {
            difference += step >> 2;
        }
        if nibble & 2 != 0 {
            difference += step >> 1;
        }
        if nibble & 4 != 0 {
            difference += step;
        }
        if nibble & 8 != 0 {
            self.predictor -= difference;
        } else {
            self.predictor += difference;
        }
        self.predictor = self.predictor.clamp(i16::MIN as i32, i16::MAX as i32);
        self.step_index =
            (self.step_index as i32 + INDEX_TABLE[(nibble & 7) as usize]).clamp(0, 88) as usize;
        self.predictor as i16
    }
}

const INDEX_TABLE: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn high_first_and_continuous() {
        let mut decoder = ImaAdpcmDecoder::default();
        let mut pcm = Vec::new();
        decoder.decode(&[0x17], 100, &mut pcm);
        decoder.decode(&[0x80], 100, &mut pcm);
        assert_eq!(pcm, [1., 12., 10., 11.].map(|x| x / 32768.0));
    }
    #[test]
    fn mute_is_silent_and_gain_cannot_clip_past_full_scale() {
        let mut decoder = ImaAdpcmDecoder::default();
        decoder.reset(32000, 255);
        let mut pcm = Vec::new();
        decoder.decode(&[0x77], 0, &mut pcm);
        decoder.decode(&[0x77], 400, &mut pcm);
        assert_eq!(pcm, [0., 0., 1., 1.]);
    }
}
