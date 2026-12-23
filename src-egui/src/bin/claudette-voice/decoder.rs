//! Distil-Whisper decoding for the native desktop. It does language
//! detection, prompt, suppression mask and greedy decoding.
//! Only the worker owns the model. Its lifetime is one request.
use candle_core::{D, Device, IndexOp, Tensor};
use candle_nn::{VarBuilder, ops::softmax};
use candle_transformers::models::whisper::{self, Config, audio};
use std::path::Path;
use tokenizers::Tokenizer;

pub const TARGET_SAMPLE_RATE: u32 = whisper::SAMPLE_RATE as u32;
const WHISPER_LANGUAGE_CODES: [&str; 99] = [
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it",
    "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur",
    "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn", "sr", "az", "sl", "kn",
    "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si",
    "km", "sn", "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo",
    "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "haw", "ln",
    "ha", "ba", "jw", "su",
];

struct WhisperDecoder {
    model: whisper::model::Whisper,
    tokenizer: Tokenizer,
    suppress_tokens: Tensor,
    sot_token: u32,
    transcribe_token: u32,
    eot_token: u32,
    no_speech_token: Option<u32>,
    no_timestamps_token: u32,
    language_token: Option<u32>,
}

struct WhisperDecodingResult {
    text: String,
    avg_logprob: f64,
    no_speech_prob: f64,
}

impl WhisperDecoder {
    fn new(
        model: whisper::model::Whisper,
        tokenizer: Tokenizer,
        device: &Device,
    ) -> Result<Self, String> {
        let no_timestamps_token = token_id(&tokenizer, whisper::NO_TIMESTAMPS_TOKEN)?;
        let suppress_tokens = (0..model.config.vocab_size as u32)
            .map(|index| {
                if model.config.suppress_tokens.contains(&index) {
                    f32::NEG_INFINITY
                } else {
                    0.0
                }
            })
            .collect::<Vec<_>>();
        let suppress_tokens = Tensor::new(suppress_tokens.as_slice(), device)
            .map_err(|e| format!("Failed to build Whisper token suppression mask: {e}"))?;

        Ok(Self {
            sot_token: token_id(&tokenizer, whisper::SOT_TOKEN)?,
            transcribe_token: token_id(&tokenizer, whisper::TRANSCRIBE_TOKEN)?,
            eot_token: token_id(&tokenizer, whisper::EOT_TOKEN)?,
            no_speech_token: whisper::NO_SPEECH_TOKENS
                .iter()
                .find_map(|token| token_id(&tokenizer, token).ok()),
            no_timestamps_token,
            language_token: None,
            model,
            tokenizer,
            suppress_tokens,
        })
    }

    fn run(&mut self, mel: &Tensor) -> Result<String, String> {
        if self.language_token.is_none() {
            self.language_token = self.detect_language_token(mel)?;
        }
        let (_, _, content_frames) = mel
            .dims3()
            .map_err(|e| format!("Invalid Whisper mel tensor: {e}"))?;
        let mut seek = 0;
        let mut text = String::new();

        while seek < content_frames {
            let segment_size = usize::min(content_frames - seek, whisper::N_FRAMES);
            let segment = mel
                .narrow(2, seek, segment_size)
                .map_err(|e| format!("Failed to slice Whisper mel segment: {e}"))?;
            let decoded = self.decode(&segment)?;
            if decoded.no_speech_prob > whisper::NO_SPEECH_THRESHOLD
                && decoded.avg_logprob < whisper::LOGPROB_THRESHOLD
            {
                seek += segment_size;
                continue;
            }
            if !decoded.text.trim().is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(decoded.text.trim());
            }
            seek += segment_size;
        }

        Ok(text.trim().to_string())
    }

    fn detect_language_token(&mut self, mel: &Tensor) -> Result<Option<u32>, String> {
        let language_token_ids = WHISPER_LANGUAGE_CODES
            .iter()
            .filter_map(|code| self.tokenizer.token_to_id(&format!("<|{code}|>")))
            .collect::<Vec<_>>();
        if language_token_ids.is_empty() {
            return Ok(None);
        }

        let (_, _, seq_len) = mel
            .dims3()
            .map_err(|e| format!("Invalid Whisper mel tensor: {e}"))?;
        let mel = mel
            .narrow(
                2,
                0,
                usize::min(seq_len, self.model.config.max_source_positions),
            )
            .map_err(|e| format!("Failed to slice Whisper language mel segment: {e}"))?;
        let audio_features = self
            .model
            .encoder
            .forward(&mel, true)
            .map_err(|e| format!("Whisper language encoder failed: {e}"))?;
        let tokens = Tensor::new(&[[self.sot_token]], mel.device())
            .map_err(|e| format!("Failed to build Whisper language token tensor: {e}"))?;
        let token_ids = Tensor::new(language_token_ids.as_slice(), mel.device())
            .map_err(|e| format!("Failed to build Whisper language token list: {e}"))?;
        let decoded = self
            .model
            .decoder
            .forward(&tokens, &audio_features, true)
            .map_err(|e| format!("Whisper language decoder failed: {e}"))?;
        let logits = self
            .model
            .decoder
            .final_linear(
                &decoded
                    .i(..1)
                    .map_err(|e| format!("Failed to slice Whisper language logits: {e}"))?,
            )
            .and_then(|logits| logits.i(0))
            .and_then(|logits| logits.i(0))
            .and_then(|logits| logits.index_select(&token_ids, 0))
            .map_err(|e| format!("Whisper language logits failed: {e}"))?;
        let probs = softmax(&logits, D::Minus1)
            .map_err(|e| format!("Whisper language softmax failed: {e}"))?;
        let values = probs
            .to_vec1::<f32>()
            .map_err(|e| format!("Failed to read Whisper language probabilities: {e}"))?;
        values
            .iter()
            .enumerate()
            .max_by(|(_, left), (_, right)| left.total_cmp(right))
            .map(|(index, _)| Some(language_token_ids[index]))
            .ok_or_else(|| "Whisper returned no language probabilities".to_string())
    }

    fn decode(&mut self, mel: &Tensor) -> Result<WhisperDecodingResult, String> {
        let audio_features = self
            .model
            .encoder
            .forward(mel, true)
            .map_err(|e| format!("Whisper encoder failed: {e}"))?;
        let mut tokens = decoder_prompt_tokens(
            self.sot_token,
            self.language_token,
            self.transcribe_token,
            self.no_timestamps_token,
        );
        let sample_len = self.model.config.max_target_positions / 2;
        let mut sum_logprob = 0.0_f64;
        let mut generated_tokens = 0_usize;
        let mut no_speech_prob = f64::NAN;

        for index in 0..sample_len {
            let tokens_tensor = Tensor::new(tokens.as_slice(), mel.device())
                .and_then(|tensor| tensor.unsqueeze(0))
                .map_err(|e| format!("Failed to build Whisper token tensor: {e}"))?;
            let decoded = self
                .model
                .decoder
                .forward(&tokens_tensor, &audio_features, index == 0)
                .map_err(|e| format!("Whisper decoder failed: {e}"))?;
            if index == 0
                && let Some(no_speech_token) = self.no_speech_token
            {
                let logits =
                    self.model
                        .decoder
                        .final_linear(&decoded.i(..1).map_err(|e| {
                            format!("Failed to slice Whisper no-speech logits: {e}")
                        })?)
                        .and_then(|logits| logits.i(0))
                        .and_then(|logits| logits.i(0))
                        .map_err(|e| format!("Whisper no-speech logits failed: {e}"))?;
                no_speech_prob = softmax(&logits, D::Minus1)
                    .and_then(|probs| probs.i(no_speech_token as usize))
                    .and_then(|prob| prob.to_scalar::<f32>())
                    .map_err(|e| format!("Whisper no-speech probability failed: {e}"))?
                    as f64;
            }
            let (_, seq_len, _) = decoded
                .dims3()
                .map_err(|e| format!("Invalid Whisper decoder output: {e}"))?;
            let logits = self
                .model
                .decoder
                .final_linear(
                    &decoded
                        .i((..1, seq_len - 1..))
                        .map_err(|e| format!("Failed to slice Whisper logits: {e}"))?,
                )
                .and_then(|logits| logits.i(0))
                .and_then(|logits| logits.i(0))
                .and_then(|logits| logits.broadcast_add(&self.suppress_tokens))
                .map_err(|e| format!("Whisper logits failed: {e}"))?;
            let (next_token, next_prob) = greedy_token_with_prob(&logits)?;
            tokens.push(next_token);
            if next_token == self.eot_token {
                break;
            }
            generated_tokens += 1;
            if next_prob > 0.0 {
                sum_logprob += next_prob.ln();
            }
        }

        let text = self
            .tokenizer
            .decode(&tokens, true)
            .map(|text| text.trim().to_string())
            .map_err(|e| format!("Failed to decode Whisper tokens: {e}"))?;
        Ok(WhisperDecodingResult {
            text,
            avg_logprob: sum_logprob / generated_tokens.max(1) as f64,
            no_speech_prob,
        })
    }
}

fn decoder_prompt_tokens(
    sot_token: u32,
    language_token: Option<u32>,
    transcribe_token: u32,
    no_timestamps_token: u32,
) -> Vec<u32> {
    let mut tokens = vec![sot_token];
    if let Some(language_token) = language_token {
        tokens.push(language_token);
    }
    tokens.push(transcribe_token);
    tokens.push(no_timestamps_token);
    tokens
}

fn greedy_token_with_prob(logits: &Tensor) -> Result<(u32, f64), String> {
    let probs = softmax(logits, D::Minus1).map_err(|e| format!("Whisper softmax failed: {e}"))?;
    let values = probs
        .to_vec1::<f32>()
        .map_err(|e| format!("Failed to read Whisper logits: {e}"))?;
    values
        .iter()
        .enumerate()
        .max_by(|(_, left), (_, right)| left.total_cmp(right))
        .map(|(index, prob)| (index as u32, f64::from(*prob)))
        .ok_or_else(|| "Whisper returned no token logits".to_string())
}

fn token_id(tokenizer: &Tokenizer, token: &str) -> Result<u32, String> {
    tokenizer
        .token_to_id(token)
        .ok_or_else(|| format!("Whisper tokenizer is missing token {token}"))
}

pub fn transcribe(cache_path: &Path, samples: &[f32]) -> Result<String, String> {
    let config_path = cache_path.join("config.json");
    let tokenizer_path = cache_path.join("tokenizer.json");
    let weights_path = cache_path.join("model.safetensors");
    let config: Config = serde_json::from_str(
        &std::fs::read_to_string(&config_path)
            .map_err(|e| format!("Failed to read Whisper config: {e}"))?,
    )
    .map_err(|e| format!("Failed to parse Whisper config: {e}"))?;
    let tokenizer = Tokenizer::from_file(&tokenizer_path)
        .map_err(|e| format!("Failed to load tokenizer: {e}"))?;
    if !matches!(config.num_mel_bins, 80 | 128) {
        return Err("Unsupported Whisper configuration".into());
    }
    #[cfg(target_os = "macos")]
    let (device, backend_label) = (
        Device::new_metal(0).map_err(|e| format!("Could not start Metal: {e}"))?,
        "Metal",
    );
    #[cfg(not(target_os = "macos"))]
    let (device, backend_label) = (Device::Cpu, "CPU");
    let mel_filters = build_mel_filters(config.num_mel_bins);
    let mel = audio::pcm_to_mel(&config, samples, &mel_filters);
    let mel_len = mel.len() / config.num_mel_bins;
    let mel = Tensor::from_vec(mel, (1, config.num_mel_bins, mel_len), &device)
        .map_err(|e| format!("Failed to build Whisper mel tensor on {backend_label}: {e}"))?;
    let var_builder = VarBuilder::from_buffered_safetensors(
        std::fs::read(weights_path).map_err(|e| format!("Cannot read Whisper weights: {e}"))?,
        whisper::DTYPE,
        &device,
    )
    .map_err(|e| format!("Failed to load Whisper weights on {backend_label}: {e}"))?;
    let model = whisper::model::Whisper::load(&var_builder, config)
        .map_err(|e| format!("Failed to initialize Whisper model on {backend_label}: {e}"))?;
    let mut decoder = WhisperDecoder::new(model, tokenizer, &device)?;
    drop(var_builder);
    decoder
        .run(&mel)
        .map_err(|e| format!("Whisper transcription failed on {backend_label}: {e}"))
}

fn build_mel_filters(num_mel_bins: usize) -> Vec<f32> {
    let freq_bins = whisper::N_FFT / 2 + 1;
    let min_mel = hz_to_mel(0.0);
    let max_mel = hz_to_mel(TARGET_SAMPLE_RATE as f32 / 2.0);
    let mel_points = (0..num_mel_bins + 2)
        .map(|index| {
            let fraction = index as f32 / (num_mel_bins + 1) as f32;
            mel_to_hz(min_mel + fraction * (max_mel - min_mel))
        })
        .collect::<Vec<_>>();
    let fft_freqs = (0..freq_bins)
        .map(|index| index as f32 * TARGET_SAMPLE_RATE as f32 / whisper::N_FFT as f32)
        .collect::<Vec<_>>();
    let mut filters = vec![0.0; num_mel_bins * freq_bins];

    for mel_index in 0..num_mel_bins {
        let left = mel_points[mel_index];
        let center = mel_points[mel_index + 1];
        let right = mel_points[mel_index + 2];
        for (freq_index, freq) in fft_freqs.iter().copied().enumerate() {
            let value = if freq < left || freq > right {
                0.0
            } else if freq <= center {
                (freq - left) / (center - left)
            } else {
                (right - freq) / (right - center)
            };
            filters[mel_index * freq_bins + freq_index] = value.max(0.0);
        }
    }

    filters
}

fn hz_to_mel(hz: f32) -> f32 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f32) -> f32 {
    700.0 * (10_f32.powf(mel / 2595.0) - 1.0)
}
