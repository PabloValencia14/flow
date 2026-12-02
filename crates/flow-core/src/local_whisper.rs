//! Optional local Whisper implementation. Requires a local ggml model and a CPU build of whisper.cpp.
use crate::{audio::{pcm,SpeechProfile},dictation::{self,AsrConfidence},engines::Transcription,protocol::MeetingSegmentRequest};
use std::{path::{Path,PathBuf},sync::atomic::{AtomicBool,Ordering}};
use whisper_rs::{WhisperContext,WhisperContextParameters,FullParams,SamplingStrategy};

#[derive(Debug,thiserror::Error)]
pub enum LocalWhisperError{
    #[error("unsupported model; choose tiny, base or small")] Model,
    #[error("expected 16 kHz mono PCM16 WAV")] Audio,
    #[error("local Whisper model unavailable")] Missing,
    #[error("Whisper failed: {0}")] Whisper(#[from]whisper_rs::WhisperError),
    #[error("transcription cancelled")] Cancelled,
}
pub fn model_path(directory:&Path,model:&str)->Result<PathBuf,LocalWhisperError>{
    let model=model.trim().to_ascii_lowercase();
    if !matches!(model.as_str(),"tiny"|"base"|"small"){return Err(LocalWhisperError::Model)}
    Ok(directory.join(format!("ggml-{model}.bin")))
}
pub struct LocalWhisper{context:WhisperContext}
impl LocalWhisper{
    pub fn open(path:&Path)->Result<Self,LocalWhisperError>{
        if !path.is_file(){return Err(LocalWhisperError::Missing)}
        let params=WhisperContextParameters::default();
        Ok(Self{context:WhisperContext::new_with_params(path,params)?})
    }
    pub fn transcribe(&self,wav:&[u8],preview:bool,cancel:std::sync::Arc<AtomicBool>)->Result<Transcription,LocalWhisperError>{
        if cancel.load(Ordering::Relaxed){return Err(LocalWhisperError::Cancelled)}
        let (channels,rate,bytes)=pcm(wav).ok_or(LocalWhisperError::Audio)?;
        if channels!=1||rate!=16000{return Err(LocalWhisperError::Audio)}
        let samples:Vec<f32>=bytes.chunks_exact(2).map(|p|i16::from_le_bytes([p[0],p[1]]) as f32/32768.0).collect();
        let profile=SpeechProfile::from_wave(wav);
        if samples.is_empty()||profile.as_ref().is_some_and(|p|!p.has_speech(None)){return Ok(Transcription{text:String::new(),segments:Vec::new()})}
        let mut state=self.context.create_state()?;
        let mut params=FullParams::new(SamplingStrategy::Greedy{best_of:1});
        params.set_language(Some("es"));
        params.set_n_threads((std::thread::available_parallelism().map(|n|n.get()).unwrap_or(4)/2).clamp(4,8) as i32);
        params.set_no_speech_thold(0.6);params.set_logprob_thold(-1.0);
        params.set_print_progress(false);params.set_print_realtime(false);params.set_print_timestamps(false);params.set_print_special(false);
        if preview{params.set_no_context(true);params.set_audio_ctx(256);}
        let flag=cancel.clone();
        params.set_abort_callback_safe(move||flag.load(Ordering::Relaxed));
        let result=state.full(params,&samples);
        if cancel.load(Ordering::Relaxed){return Err(LocalWhisperError::Cancelled)}
        result?;
        let mut segments=Vec::new();
        for index in 0..state.full_n_segments(){
            let Some(s)=state.get_segment(index) else{continue};
            let start=s.start_timestamp()*10;let end=s.end_timestamp()*10;
            let confidence=AsrConfidence{no_speech_probability:Some(s.no_speech_probability() as f64),..Default::default()};
            let text=dictation::clean_asr_segment_text(s.to_str()?,confidence);
            if text.is_empty()||dictation::needs_audio_energy_confirmation(&text,confidence)&&profile.as_ref().is_some_and(|p|!p.has_speech(Some((start,end)))){continue}
            segments.push(MeetingSegmentRequest{segment_id:index.to_string(),speaker:"Persona 1".into(),start_ms:start,end_ms:end,text});
        }
        Ok(Transcription{text:segments.iter().map(|s|s.text.as_str()).collect::<Vec<_>>().join(" "),segments})
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn model_path_is_restricted(){assert_eq!(model_path(Path::new("models")," SMALL ").unwrap(),Path::new("models").join("ggml-small.bin"));assert!(model_path(Path::new("models"),"../other").is_err());}
}
