use flow_core::local_whisper::LocalWhisper;
use serde_json::{json,Value};
use std::{path::PathBuf,sync::{Arc,Mutex,OnceLock,atomic::{AtomicBool,Ordering}}};
static SESSION:OnceLock<Mutex<Option<(PathBuf,LocalWhisper)>>>=OnceLock::new();
pub fn invoke(request:Value,wav:Vec<u8>,cancel:Arc<AtomicBool>)->String{
    let result=std::panic::catch_unwind(||{
        if cancel.load(Ordering::Acquire){return json!({"ok":false,"error":"cancelled"})}
        let Some(path)=request.get("modelPath").and_then(Value::as_str).map(PathBuf::from) else{return json!({"ok":false,"error":"invalid_model"})};
        let cache=SESSION.get_or_init(||Mutex::new(None));
        let Ok(mut cache)=cache.lock() else{return json!({"ok":false,"error":"whisper_cache_failed"})};
        if cancel.load(Ordering::Acquire){return json!({"ok":false,"error":"cancelled"})}
        if cache.as_ref().is_none_or(|(p,_)|p!=&path){
            match LocalWhisper::open(&path){
                Ok(session)=>*cache=Some((path,session)),
                Err(_)=>return json!({"ok":false,"error":"whisper_model_failed"})
            }
        }
        let Some((_,session))=cache.as_ref() else{return json!({"ok":false,"error":"whisper_cache_failed"})};
        match request["operation"].as_str(){
            Some("whisper_open")=>json!({"ok":true,"value":true}),
            Some("whisper_transcribe")=>match session.transcribe(&wav,request["preview"].as_bool().unwrap_or(false),cancel.clone()){
                Ok(value)=>json!({"ok":true,"value":value}),
                Err(_)=>json!({"ok":false,"error":if cancel.load(Ordering::Acquire){"cancelled"}else{"whisper_transcription_failed"}})
            },
            _=>json!({"ok":false,"error":"invalid_request"})
        }
    });
    result.unwrap_or_else(|_|json!({"ok":false,"error":"native_panic"})).to_string()
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn missing_model_and_cancel(){
        let r=json!({"operation":"whisper_open","modelPath":"missing-ggml-test.bin"});
        let result:Value=serde_json::from_str(&invoke(r.clone(),vec![],Arc::new(AtomicBool::new(false)))).unwrap();
        assert_eq!(result["error"],"whisper_model_failed");
        let result:Value=serde_json::from_str(&invoke(r,vec![],Arc::new(AtomicBool::new(true)))).unwrap();
        assert_eq!(result["error"],"cancelled");
    }
}
