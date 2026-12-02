//! Native bridge for the existing platform frontends. UTF-8 JSON request/response.
use flow_core::dictation::{self,AsrConfidence,CorrectionOptions};
use serde::Deserialize;
use serde_json::{json,Value};
use std::ffi::{CStr,CString,c_char};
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
    let req:Request=serde_json::from_str(input).map_err(|e|e.to_string())?;
    let options=req.options.into();
    let confidence=AsrConfidence{no_speech_probability:req.no_speech_probability,avg_log_prob:req.avg_log_prob,compression_ratio:req.compression_ratio,token_probability:req.token_probability};
    Ok(match req.operation.as_str(){
        "prepare"=>json!(dictation::prepare_for_correction(&req.text,&options)),
        "clean"=>json!(dictation::clean_final(&req.text,&options)),
        "accept"=>json!(dictation::try_accept_model_correction(&req.original,&req.text,&options)),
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
