use flow_core::wave_sink::WaveSink;
use jni::{JNIEnv,objects::{JObject,JString,JByteArray},sys::{jlong,jint,jfloat}};
use std::{collections::HashMap,path::Path,sync::{Mutex,OnceLock,atomic::{AtomicI64,Ordering}}};
static NEXT:AtomicI64=AtomicI64::new(1);
static SINKS:OnceLock<Mutex<HashMap<i64,WaveSink>>>=OnceLock::new();
fn sinks()->&'static Mutex<HashMap<i64,WaveSink>>{SINKS.get_or_init(||Mutex::new(HashMap::new()))}
#[no_mangle]
pub extern "system" fn Java_com_pablo_flow_RustCore_nativeWaveOpen(mut env:JNIEnv<'_>,_:JObject<'_>,path:JString<'_>)->jlong{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let path:String=match env.get_string(&path){Ok(s)=>s.into(),Err(_)=>return 0};
        let Ok(sink)=WaveSink::create(Path::new(&path),16000,1) else{return 0};
        let id=NEXT.fetch_add(1,Ordering::Relaxed);
        let Ok(mut map)=sinks().lock() else{return 0};
        map.insert(id,sink);id
    })).unwrap_or(0)
}
#[no_mangle]
pub extern "system" fn Java_com_pablo_flow_RustCore_nativeWaveAppend(env:JNIEnv<'_>,_:JObject<'_>,id:jlong,buffer:JByteArray<'_>,count:jint)->jfloat{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        if count<=0||count>256*1024{return -1.0}
        let Ok(bytes)=env.convert_byte_array(buffer) else{return -1.0};
        let Some(pcm)=bytes.get(..count as usize) else{return -1.0};
        let Ok(mut map)=sinks().lock() else{return -1.0};
        map.get_mut(&id).and_then(|sink|sink.append(pcm).ok()).unwrap_or(-1.0)
    })).unwrap_or(-1.0)
}
#[no_mangle]
pub extern "system" fn Java_com_pablo_flow_RustCore_nativeWaveClose(_:JNIEnv<'_>,_:JObject<'_>,id:jlong,publish:jint)->jlong{
    std::panic::catch_unwind(||{
        let sink=match sinks().lock(){Ok(mut map)=>map.remove(&id),Err(_)=>None};
        let Some(sink)=sink else{return -1};
        if publish==0{drop(sink);return 0}
        sink.finish().map(|n|n as i64).unwrap_or(-1)
    }).unwrap_or(-1)
}
