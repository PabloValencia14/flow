use super::Options;
use flow_core::{engines::{Groq,Ollama,CorrectionContext,EngineError},protocol::MeetingSegmentRequest};
use serde::Deserialize;
use serde_json::{json,Value};
use std::sync::{OnceLock,atomic::{AtomicBool,Ordering}};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct EngineRequest{
    operation:String,
    #[serde(default)]api_key:String,
    #[serde(default)]text:String,
    #[serde(default)]file_name:String,
    #[serde(default)]model:String,
    #[serde(default)]options:Options,
    target_app:Option<String>,
    #[serde(default)]dictionary:Vec<(String,Option<String>)>,
    style_instruction:Option<String>,
    #[serde(default)]segments:Vec<MeetingSegmentRequest>,
}
static RUNTIME:OnceLock<tokio::runtime::Runtime>=OnceLock::new();
fn error(e:EngineError)->Value{
    let (code,status)=match e{
        EngineError::RateLimit=>("rate_limit",Some(429)),
        EngineError::Status(s)=>("http_status",Some(s)),
        EngineError::Http(_)=>("transport",None),
        EngineError::MissingCredential=>("missing_credential",None),
        EngineError::InvalidModel=>("invalid_model",None),
        EngineError::AudioSize=>("invalid_audio",None),
        EngineError::InvalidResponse=>("invalid_response",None),
    };
    json!({"ok":false,"error":code,"status":status})
}
async fn run(req:EngineRequest,audio:Vec<u8>)->Result<Value,EngineError>{
    let context=CorrectionContext{target_app:req.target_app,dictionary:req.dictionary,options:req.options.into(),style_instruction:req.style_instruction.unwrap_or_else(||CorrectionContext::default().style_instruction)};
    match req.operation.as_str(){
        "groq_transcribe"=>Ok(json!(Groq::new(req.api_key)?.transcribe(audio,&req.file_name).await?)),
        "groq_correct"=>Ok(json!(Groq::new(req.api_key)?.correct(&req.text,&context).await?)),
        "groq_summary"=>Ok(json!(Groq::new(req.api_key)?.analyze_meeting(&req.text).await?)),
        "groq_segments"=>Ok(json!(Groq::new(req.api_key)?.correct_segments(&req.segments).await?)),
        "ollama_correct"=>Ok(json!(Ollama::new()?.correct(&req.text,&req.model,&context).await?)),
        "ollama_models"=>Ok(json!(Ollama::new()?.models().await?)),
        _=>Err(EngineError::InvalidResponse)
    }
}
async fn wait_cancel(flag:&AtomicBool){
    while !flag.load(Ordering::Acquire){tokio::time::sleep(Duration::from_millis(25)).await;}
}
pub fn invoke(input:&str,audio:Vec<u8>,cancel:&AtomicBool)->String{
    let result=std::panic::catch_unwind(||{
        let req=match serde_json::from_str::<EngineRequest>(input){Ok(r)=>r,Err(_)=>return json!({"ok":false,"error":"invalid_request"})};
        if cancel.load(Ordering::Acquire){return json!({"ok":false,"error":"cancelled"})}
        let rt=RUNTIME.get_or_init(||tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("native runtime"));
        rt.block_on(async{
            tokio::select!{
                biased;
                _=wait_cancel(cancel)=>json!({"ok":false,"error":"cancelled"}),
                result=run(req,audio)=>match result{Ok(value)=>json!({"ok":true,"value":value}),Err(e)=>error(e)}
            }
        })
    });
    result.unwrap_or_else(|_|json!({"ok":false,"error":"native_panic"})).to_string()
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn no_network_on_cancel_or_missing_key(){
        let flag=AtomicBool::new(true);
        let v:Value=serde_json::from_str(&invoke(r#"{"operation":"groq_transcribe"}"#,vec![],&flag)).unwrap();
        assert_eq!(v["error"],"cancelled");
        let v:Value=serde_json::from_str(&invoke(r#"{"operation":"groq_transcribe"}"#,vec![],&AtomicBool::new(false))).unwrap();
        assert_eq!(v["error"],"missing_credential");
    }
}
