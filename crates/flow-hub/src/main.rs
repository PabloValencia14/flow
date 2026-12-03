mod store;
#[cfg(windows)]
mod windows_service_host;
use axum::{body::Body, extract::{ Path, Query, Request, State, ws::{WebSocketUpgrade,Message}}, http::{StatusCode,header}, middleware::{self,Next}, response::{IntoResponse,Response}, routing::{get,post}, Json,Router};
use flow_core::protocol::*;
use serde::Deserialize;
use serde_json::{json,Value};
use std::{path::PathBuf,sync::Arc};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast,Mutex};
use tower::ServiceExt;
use tower_http::services::ServeFile;
use store::Store;
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

#[derive(Clone)]
struct App { store:Arc<Store>, token:Arc<String>, bus:broadcast::Sender<SyncEvent>, writes:Arc<Mutex<()>> }
type ApiResult<T> = Result<T,ApiError>;
struct ApiError(StatusCode,&'static str);
impl IntoResponse for ApiError { fn into_response(self)->Response {(self.0,Json(json!({"error":self.1}))).into_response()} }
fn bad(code:&'static str)->ApiError {ApiError(StatusCode::BAD_REQUEST,code)}
fn missing(code:&'static str)->ApiError {ApiError(StatusCode::NOT_FOUND,code)}
async fn db<T:Send+'static>(a:&App,f:impl FnOnce(&Store)->anyhow::Result<T>+Send+'static)->ApiResult<T> {
    let store=a.store.clone();
    tokio::task::spawn_blocking(move||f(&store)).await.map_err(|_|ApiError(StatusCode::INTERNAL_SERVER_ERROR,"database_task_failed"))?.map_err(|e|{eprintln!("FlowHub storage error: {e}");ApiError(StatusCode::INTERNAL_SERVER_ERROR,"storage_error")})
}
async fn auth(State(a):State<App>,req:Request,next:Next)->Response {
    if !a.token.trim().is_empty() && (req.uri().path()=="/v1"||req.uri().path().starts_with("/v1/")) {
        let actual=req.headers().get(header::AUTHORIZATION).map(|v|v.as_bytes()).unwrap_or_default();
        let expected=format!("Bearer {}",a.token);
        if !bool::from(actual.ct_eq(expected.as_bytes())) {return ApiError(StatusCode::UNAUTHORIZED,"application_auth_required").into_response();}
    }
    next.run(req).await
}
async fn health(State(a):State<App>)->Response {
    let ok=db(&a,|s|s.health()).await.is_ok();
    (if ok{StatusCode::OK}else{StatusCode::SERVICE_UNAVAILABLE},Json(json!({"status":if ok{"ok"}else{"degraded"},"service":"flow-hub","database":if ok{"ok"}else{"error"}}))).into_response()
}
async fn devices(State(a):State<App>)->ApiResult<Json<Vec<DeviceView>>> { Ok(Json(db(&a,|s|s.devices()).await?)) }
async fn device(State(a):State<App>,Json(req):Json<DeviceRequest>)->ApiResult<Json<DeviceView>> {
    if req.device_id.trim().is_empty()||req.name.trim().is_empty(){return Err(bad("device_id_and_name_required"))}
    let _guard=a.writes.lock().await;
    let (view,event)=db(&a,move|s|s.device(req)).await?;
    if let Some(e)=event{let _=a.bus.send(e);}
    Ok(Json(view))
}
#[derive(Deserialize)] struct Pull { after:Option<i64>,limit:Option<i64> }
async fn pull(State(a):State<App>,Query(q):Query<Pull>)->ApiResult<Json<Vec<SyncEvent>>> {Ok(Json(db(&a,move|s|s.pull(q.after.unwrap_or(0),q.limit.unwrap_or(500))).await?))}
async fn push(State(a):State<App>,Json(req):Json<SyncPushRequest>)->ApiResult<Json<SyncPushResponse>> {
    if req.device_id.trim().is_empty(){return Err(bad("device_id_required"))}
    if req.operations.is_empty(){return Err(bad("operations_required"))}
    if req.operations.len()>500{return Err(bad("too_many_operations"))}
    if req.operations.iter().any(|o|[&o.entity,&o.entity_id,&o.operation].iter().any(|s|s.trim().is_empty())){return Err(bad("invalid_operation"))}
    let _guard=a.writes.lock().await;
    let result=db(&a,move|s|s.push(req)).await?;
    for e in &result.events{let _=a.bus.send(e.clone());}
    Ok(Json(result))
}
async fn meetings(State(a):State<App>)->ApiResult<Json<Vec<MeetingView>>>{Ok(Json(db(&a,|s|s.meetings()).await?))}
async fn create_meeting(State(a):State<App>,Json(req):Json<MeetingRequest>)->ApiResult<impl IntoResponse>{
    if req.title.trim().is_empty(){return Err(bad("title_required"))}
    let _guard=a.writes.lock().await;
    let (view,event)=db(&a,move|s|s.create_meeting(req)).await?;
    if let Some(e)=event{let _=a.bus.send(e);}
    let location=format!("/v1/meetings/{}",view.meeting_id);
    Ok((StatusCode::CREATED,[(header::LOCATION,location)],Json(view)))
}
#[derive(Deserialize)] struct AudioQuery{filename:Option<String>}
// Stream into a same-volume temporary file; hash incrementally. Never hold a
// SQL write lock while the network uploads a meeting. Temporary files are
// removed automatically on rejection/disconnect, and published only after validation.
async fn upload(State(a):State<App>,Path(mid):Path<String>,Query(q):Query<AudioQuery>,headers:axum::http::HeaderMap,body:Body)->ApiResult<Json<AudioAssetView>>{
    use sha2::{Digest,Sha256};
    let io_error=||ApiError(StatusCode::INTERNAL_SERVER_ERROR,"audio_write_failed");
    let max=std::env::var("FLOW_HUB_MAX_AUDIO_BYTES").ok().and_then(|v|v.parse::<u64>().ok()).filter(|v|*v>0).unwrap_or(4*1024*1024*1024);
    let declared=headers.get(header::CONTENT_LENGTH).and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok());
    if mid.trim().is_empty()||declared==Some(0){return Err(bad("meeting_id_and_audio_required"))}
    if declared.is_some_and(|n|n>max){return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE,"audio_too_large"))}
    let root=a.store.audio_root();
    tokio::fs::create_dir_all(&root).await.map_err(|_|io_error())?;
    let temp=tempfile::Builder::new().prefix("upload-").suffix(".partial").tempfile_in(root).map_err(|_|io_error())?;
    let mut target=tokio::fs::File::from_std(temp.reopen().map_err(|_|io_error())?);
    let mut source=body.into_data_stream();
    let mut digest=Sha256::new();let mut size=0u64;
    while let Some(chunk)=source.next().await{
        let chunk=chunk.map_err(|_|bad("audio_read_failed"))?;
        size=size.checked_add(chunk.len() as u64).ok_or(ApiError(StatusCode::PAYLOAD_TOO_LARGE,"audio_too_large"))?;
        if size>max||size>i64::MAX as u64{return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE,"audio_too_large"))}
        digest.update(&chunk);
        target.write_all(&chunk).await.map_err(|_|io_error())?;
    }
    if size==0||declared.is_some_and(|n|n!=size){return Err(bad("meeting_id_and_audio_required"))}
    target.flush().await.map_err(|_|io_error())?;
    target.sync_all().await.map_err(|_|io_error())?;
    drop(target);
    let hash=format!("{:x}",digest.finalize());
    let expected=headers.get("X-Flow-SHA256").and_then(|v|v.to_str().ok()).unwrap_or_default();
    if !expected.trim().is_empty()&&!hash.eq_ignore_ascii_case(expected.trim()){return Err(bad("audio_sha256_mismatch"))}
    let _guard=a.writes.lock().await;
    let result=db(&a,move|s|s.publish_audio(&mid,q.filename.as_deref().unwrap_or(""),hash,size,temp)).await?.ok_or_else(||missing("meeting_not_found"))?;
    Ok(Json(result))
}
async fn download(State(a):State<App>,Path(mid):Path<String>,req:Request)->ApiResult<Response>{
    let path=db(&a,move|s|s.audio_path(&mid)).await?.ok_or_else(||missing("audio_not_found"))?;
    let response=ServeFile::new(path).oneshot(req).await.map_err(|_|ApiError(StatusCode::INTERNAL_SERVER_ERROR,"audio_read_failed"))?;
    Ok(response.into_response())
}
async fn websocket(State(a):State<App>,ws:WebSocketUpgrade)->Response{
    let mut rx=a.bus.subscribe();
    ws.on_upgrade(move|mut socket|async move{
        loop{tokio::select!{
            event=rx.recv()=>match event{
                Ok(e)=>{if let Ok(text)=serde_json::to_string(&e){if socket.send(Message::Text(text.into())).await.is_err(){break}}}
                Err(_)=>break,
            },
            incoming=socket.recv()=>match incoming{None|Some(Err(_))|Some(Ok(Message::Close(_)))=>break,_=>{}}
        }}
    })
}
fn setting(config:&Value,env:&str,key:&str,default:impl FnOnce()->String)->String{
    std::env::var(env).ok().or_else(||config.get("FlowHub")?.get(key)?.as_str().map(str::to_owned)).unwrap_or_else(default)
}
fn main()->anyhow::Result<()>{
    let args:Vec<String>=std::env::args().skip(1).collect();
    if args.first().is_some_and(|s|s=="--service"){
        #[cfg(windows)] {return windows_service_host::dispatch(args.get(1).map(String::as_str).unwrap_or("FlowHub"));}
        #[cfg(not(windows))] {anyhow::bail!("Windows service mode is only available on Windows");}
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(serve(async{let _=tokio::signal::ctrl_c().await;},||Ok(())))
}
async fn serve(shutdown:impl std::future::Future<Output=()>+Send+'static,ready:impl FnOnce()->anyhow::Result<()>)->anyhow::Result<()>{
    let exe=std::env::current_exe()?.parent().unwrap_or(std::path::Path::new(".")).to_path_buf();
    let config=std::fs::read(exe.join("appsettings.json")).or_else(|_|std::fs::read("appsettings.json")).ok().map(|x|serde_json::from_slice::<Value>(&x)).transpose()?.unwrap_or(Value::Null);
    let root=PathBuf::from(setting(&config,"FLOW_HUB_DATA_ROOT","DataRoot",||exe.join("data").to_string_lossy().into_owned()));
    let knowledge=PathBuf::from(setting(&config,"FLOW_HUB_KNOWLEDGE_ROOT","KnowledgeRoot",||root.join("knowledge-export").to_string_lossy().into_owned()));
    let database=PathBuf::from(setting(&config,"FLOW_HUB_DATABASE","Database",||root.join("flow.db").to_string_lossy().into_owned()));
    let url=setting(&config,"FLOW_HUB_URLS","Urls",||"http://127.0.0.1:8790".into());
    let address=url.strip_prefix("http://").ok_or_else(||anyhow::anyhow!("FLOW_HUB_URLS must be a single http://host:port listener; use a reverse proxy for HTTPS"))?.trim_end_matches('/').replace("*:","0.0.0.0:").replace("+:","0.0.0.0:");
    let token=std::env::var("FLOW_HUB_APP_TOKEN").unwrap_or_default();
    let listener=tokio::net::TcpListener::bind(&address).await?;
    let local_address = listener.local_addr()?;
    require_token_for_listener(local_address.ip(), &token)?;
    if token.trim().is_empty(){eprintln!("FlowHub v1 authentication disabled for loopback");}
    let store=Arc::new(Store{database,knowledge});store.init()?;
    let (bus,_)=broadcast::channel(2048);
    let state=App{store,token:Arc::new(token),bus,writes:Arc::new(Mutex::new(()))};
    let app=router(state);
    println!("FlowHub Rust listening on {local_address}");
    ready()?;
    let (stopping,mut stopped)=tokio::sync::watch::channel(false);
    let server=axum::serve(listener,app).with_graceful_shutdown(async move{shutdown.await;let _=stopping.send(true);});
    let mut server=Box::pin(std::future::IntoFuture::into_future(server));
    tokio::select!{
        result=&mut server=>result?,
        _=stopped.changed()=>{
            match tokio::time::timeout(std::time::Duration::from_secs(10),&mut server).await{
                Ok(result)=>result?,
                Err(_)=>eprintln!("FlowHub grace period expired; closing listener")
            }
        }
    }
    Ok(())
}

fn require_token_for_listener(address: std::net::IpAddr, token: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        address.is_loopback() || !token.trim().is_empty(),
        "FLOW_HUB_APP_TOKEN is required for a listener outside loopback"
    );
    Ok(())
}

fn router(state:App)->Router{
    Router::new().route("/healthz",get(health)).route("/v1/devices",get(devices).post(device)).route("/v1/sync/pull",get(pull)).route("/v1/sync/push",post(push)).route("/v1/meetings",get(meetings).post(create_meeting)).route("/v1/meetings/{mid}/audio",get(download).post(upload)).route("/v1/events/ws",get(websocket)).layer(middleware::from_fn_with_state(state.clone(),auth)).with_state(state)
}

#[cfg(test)]
mod http_tests{
    use super::*;
    #[test]
    fn remote_listeners_require_a_token() {
        for address in ["0.0.0.0", "::", "100.64.0.1"] {
            let address = address.parse().unwrap();
            assert!(require_token_for_listener(address, " ").is_err());
            assert!(require_token_for_listener(address, "configured").is_ok());
        }
        for address in ["127.0.0.1", "::1"] {
            assert!(require_token_for_listener(address.parse().unwrap(), "").is_ok());
        }
    }
    use axum::{body::to_bytes,http::Request as HttpRequest};
    async fn call(app:&Router,method:&str,path:&str,auth:bool,body:Value)->Response{
        let mut req=HttpRequest::builder().method(method).uri(path).header("content-type","application/json");
        if auth{req=req.header("authorization","Bearer test-token")}
        app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap()
    }
    async fn read(r:Response)->Value{serde_json::from_slice(&to_bytes(r.into_body(),1024*1024).await.unwrap()).unwrap()}
    #[tokio::test]
    async fn protocol_v1_http_roundtrip(){
        let dir=tempfile::tempdir().unwrap();
        let store=Arc::new(Store{database:dir.path().join("flow.db"),knowledge:dir.path().join("knowledge")});
        store.init().unwrap();
        let (bus,_)=broadcast::channel(32);
        let app=router(App{store,token:Arc::new("test-token".into()),bus,writes:Arc::new(Mutex::new(()))});
        assert_eq!(call(&app,"GET","/healthz",false,Value::Null).await.status(),200);
        assert_eq!(call(&app,"GET","/v1/devices",false,Value::Null).await.status(),401);
        let r=call(&app,"POST","/v1/devices",true,json!({"deviceId":"dev","name":"Windows","platform":"windows"})).await;
        assert_eq!(r.status(),200);
        let payload=json!({"deviceId":"dev","operations":[{"eventId":"e1","entity":"dictations","entityId":"one","operation":"create","payload":{"text":"hola"}}]});
        assert_eq!(read(call(&app,"POST","/v1/sync/push",true,payload.clone()).await).await["accepted"],1);
        let retry=read(call(&app,"POST","/v1/sync/push",true,payload).await).await;
        assert_eq!(retry["accepted"],0);assert_eq!(retry["acknowledgedEventIds"],json!(["e1"]));
        let r=call(&app,"POST","/v1/meetings",true,json!({"meetingId":"m1","title":"Prueba","transcript":"Hola"})).await;
        assert_eq!(r.status(),201);assert_eq!(r.headers()["location"],"/v1/meetings/m1");
        assert_eq!(call(&app,"GET","/v1/meetings",true,Value::Null).await.status(),200);
        let events=read(call(&app,"GET","/v1/sync/pull?after=0&limit=500",true,Value::Null).await).await;
        assert_eq!(events.as_array().unwrap().len(),3);
        let upload=|hash:&str|HttpRequest::builder().method("POST").uri("/v1/meetings/m1/audio?filename=test.wav").header("authorization","Bearer test-token").header("x-flow-sha256",hash).body(Body::from("abcdef")).unwrap();
        assert_eq!(app.clone().oneshot(upload("wrong")).await.unwrap().status(),400);
        let ok=app.clone().oneshot(upload("")).await.unwrap();
        assert_eq!(ok.status(),200);
        let r=app.oneshot(HttpRequest::builder().uri("/v1/meetings/m1/audio").header("authorization","Bearer test-token").header("range","bytes=1-3").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(),206);assert_eq!(&to_bytes(r.into_body(),100).await.unwrap()[..],b"bcd");
    }
}
