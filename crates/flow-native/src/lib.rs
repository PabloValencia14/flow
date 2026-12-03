//! Native bridge for the existing platform frontends. UTF-8 JSON request/response.
use flow_core::dictation::{self,AsrConfidence,CorrectionOptions};
use serde::Deserialize;
use serde_json::{json,Value};
use std::ffi::{CStr,CString,c_char};
mod engine_bridge;
mod store_bridge;
#[cfg(feature="local-whisper")]
mod whisper_bridge;
#[derive(Deserialize,Default)]
#[serde(default,rename_all="camelCase")]
struct Options{remove_fillers:Option<bool>,remove_repetitions:Option<bool>,resolve_self_corrections:Option<bool>,format_text:Option<bool>}
impl From<Options> for CorrectionOptions{
    fn from(o:Options)->Self{Self{remove_fillers:o.remove_fillers.unwrap_or(true),remove_repetitions:o.remove_repetitions.unwrap_or(true),resolve_self_corrections:o.resolve_self_corrections.unwrap_or(true),format_text:o.format_text.unwrap_or(true)}}
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Request{
    operation:String,
    #[serde(default)]text:String,
    #[serde(default)]original:String,
    #[serde(default)]options:Options,
    #[serde(default)]snippets:Vec<(String,String)>,
    no_speech_probability:Option<f64>,
    avg_log_prob:Option<f64>,
    compression_ratio:Option<f64>,
    token_probability:Option<f64>,
}
fn dispatch(input:&str)->Result<Value,String>{
    let value:Value=serde_json::from_str(input).map_err(|e|e.to_string())?;
    if value.get("operation").and_then(Value::as_str).is_some_and(|op|op.starts_with("store_")){return store_bridge::dispatch(value);}
    let req:Request=serde_json::from_value(value).map_err(|e|e.to_string())?;
    let options=req.options.into();
    let confidence=AsrConfidence{no_speech_probability:req.no_speech_probability,avg_log_prob:req.avg_log_prob,compression_ratio:req.compression_ratio,token_probability:req.token_probability};
    Ok(match req.operation.as_str(){
        "prepare"=>json!(dictation::prepare_for_correction(&req.text,&options)),
        "clean"=>json!(dictation::clean_final(&req.text,&options)),
        "finish_prose"=>json!(dictation::finish_prose(&req.text,&options)),
        "accept"=>json!(dictation::try_accept_model_correction(&req.original,&req.text,&options)),
        "merge_transcript"=>json!(flow_core::transcript::merge_overlapping(&req.original,&req.text)),
        "asr"=>json!(dictation::clean_asr_segment_text(&req.text,confidence)),
        "energy_confirmation"=>json!(dictation::needs_audio_energy_confirmation(&req.text,confidence)),
        "snippets"=>{let entries=req.snippets.iter().map(|(a,b)|(a.as_str(),b.as_str())).collect::<Vec<_>>();json!(dictation::expand_snippets(&req.text,&entries))},
        _=>return Err("unknown operation".into()),
    })
}
fn invoke(input:&str)->String{
    match std::panic::catch_unwind(||dispatch(input)){
        Ok(Ok(value))=>json!({"ok":true,"value":value}).to_string(),
        Ok(Err(_))=>json!({"ok":false,"error":"invalid_request"}).to_string(),
        Err(_)=>json!({"ok":false,"error":"native_panic"}).to_string(),
    }
}
/// # Safety
/// request must point to a readable NUL-terminated UTF-8 string for the duration of this call.
/// The returned pointer must be released exactly once with flow_free.
#[no_mangle]
pub unsafe extern "C" fn flow_call(request:*const c_char)->*mut c_char{
    if request.is_null(){return std::ptr::null_mut()}
    let result=match unsafe{CStr::from_ptr(request)}.to_str(){Ok(s)=>invoke(s),Err(_)=>json!({"ok":false,"error":"invalid_utf8"}).to_string()};
    CString::new(result).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}
/// # Safety
/// pointer must be null or a pointer returned by flow_call, not previously freed.
#[no_mangle]
pub unsafe extern "C" fn flow_free(pointer:*mut c_char){
    if !pointer.is_null(){drop(unsafe{CString::from_raw(pointer)})}
}
#[cfg(target_os="android")]
mod android{
    use super::*;
    use jni::{JNIEnv,objects::{JClass,JString},sys::jstring};
    #[no_mangle]
    pub extern "system" fn Java_com_pablo_flow_RustCore_nativeCall(mut env:JNIEnv<'_>,_class:JClass<'_>,request:JString<'_>)->jstring{
        let input:String=match env.get_string(&request){Ok(s)=>s.into(),Err(_)=>return std::ptr::null_mut()};
        env.new_string(invoke(&input)).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn bridge_text_and_null(){
        let result:Value=serde_json::from_str(&invoke(r#"{"operation":"prepare","text":"Hola eh… equipo equipo"}"#)).unwrap();
        assert_eq!(result["value"],"Hola equipo");
        let result:Value=serde_json::from_str(&invoke(r#"{"operation":"accept","original":"Hola","text":"Aquí tienes la corrección: Hola"}"#)).unwrap();
        assert_eq!(result["ok"],true);assert!(result["value"].is_null());
        let result:Value=serde_json::from_str(&invoke("not json")).unwrap();assert_eq!(result["ok"],false);
    }
}

use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
#[no_mangle]
pub extern "C" fn flow_job_new()->*mut Arc<AtomicBool>{Box::into_raw(Box::new(Arc::new(AtomicBool::new(false))))}
/// # Safety
/// Keep the job alive until cancellation callbacks and the call have returned.
#[no_mangle]
pub unsafe extern "C" fn flow_job_cancel(job:*mut Arc<AtomicBool>){if let Some(flag)=unsafe{job.as_ref()}{flag.store(true,Ordering::Release)}}
/// # Safety
/// Only free a live job after its call and callbacks have completed.
#[no_mangle]
pub unsafe extern "C" fn flow_job_free(job:*mut Arc<AtomicBool>){if !job.is_null(){drop(unsafe{Box::from_raw(job)})}}
/// # Safety
/// Request is a NUL-terminated UTF-8 string; audio contains len readable bytes.
/// The job remains alive. The returned string is owned by Rust.
#[no_mangle]
pub unsafe extern "C" fn flow_job_call(job:*const Arc<AtomicBool>,request:*const c_char,audio:*const u8,len:usize)->*mut c_char{
    if job.is_null()||request.is_null()||len>25*1024*1024||(len>0&&audio.is_null()){return std::ptr::null_mut()}
    let flag=unsafe{&*job};
    let Ok(input)=unsafe{CStr::from_ptr(request)}.to_str() else{return std::ptr::null_mut()};
    let data=if len==0{Vec::new()}else{unsafe{std::slice::from_raw_parts(audio,len)}.to_vec()};
    CString::new(job_invoke(input,data,flag)).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}
#[cfg(target_os="android")]
mod android_engine{
    use super::*;
    use jni::{JNIEnv,objects::{JObject,JString,JByteArray},sys::jstring};
    #[no_mangle]
    pub extern "system" fn Java_com_pablo_flow_RustCore_nativeEngineCall(mut env:JNIEnv<'_>,_object:JObject<'_>,request:JString<'_>,audio:JByteArray<'_>)->jstring{
        let input:String=match env.get_string(&request){Ok(s)=>s.into(),Err(_)=>return std::ptr::null_mut()};
        if env.get_array_length(&audio).map(|n|n>25*1024*1024).unwrap_or(true){return std::ptr::null_mut()}
        let data=match env.convert_byte_array(audio){Ok(v)=>v,Err(_)=>return std::ptr::null_mut()};
        let result=engine_bridge::invoke(&input,data,&AtomicBool::new(false));
        env.new_string(result).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
    }
}

fn job_invoke(input:&str,audio:Vec<u8>,flag:&Arc<AtomicBool>)->String{
    #[cfg(feature="local-whisper")]
    if let Ok(request)=serde_json::from_str::<Value>(input){
        if request.get("operation").and_then(Value::as_str).is_some_and(|s|s.starts_with("whisper_")){
            return whisper_bridge::invoke(request,audio,flag.clone())
        }
    }
    engine_bridge::invoke(input,audio,flag)
}

#[cfg(target_os="android")]
mod wave_jni;

/// Return 1 for speech, 0 for no speech, -1 for unsupported format.
/// # Safety
/// data must be readable for len bytes throughout the call.
#[no_mangle]
pub unsafe extern "C" fn flow_speech_energy(data:*const u8,len:usize,start_ms:i64,end_ms:i64)->i32{
    if data.is_null()||len>isize::MAX as usize{return -1}
    let bytes=unsafe{std::slice::from_raw_parts(data,len)};
    std::panic::catch_unwind(||{
        let range=(end_ms>start_ms).then_some((start_ms,end_ms));
        match flow_core::audio::speech_energy(bytes,range){Some(true)=>1,Some(false)=>0,None=>-1}
    }).unwrap_or(-1)
}
