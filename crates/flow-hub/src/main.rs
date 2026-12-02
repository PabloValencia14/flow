mod store;
use axum::{body::Bytes, extract::{DefaultBodyLimit, Path, Query, Request, State, ws::{WebSocketUpgrade,Message}}, http::{StatusCode,header}, middleware::{self,Next}, response::{IntoResponse,Response}, routing::{get,post}, Json,Router};
use flow_core::protocol::*;
use serde::Deserialize;
use serde_json::{json,Value};
use std::{path::PathBuf,sync::Arc};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast,Mutex};
use tower::ServiceExt;
use tower_http::services::ServeFile;
use store::Store;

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
    Ok((StatusCode::CREATED,Json(view)))
}
#[derive(Deserialize)] struct AudioQuery{filename:Option<String>}
async fn upload(State(a):State<App>,Path(mid):Path<String>,Query(q):Query<AudioQuery>,headers:axum::http::HeaderMap,data:Bytes)->ApiResult<Json<AudioAssetView>>{
    if mid.trim().is_empty()||data.is_empty(){return Err(bad("meeting_id_and_audio_required"))}
    let hash=headers.get("X-Flow-SHA256").and_then(|v|v.to_str().ok()).unwrap_or_default().to_owned();
    use sha2::{Digest,Sha256};
    if !hash.trim().is_empty()&&!format!("{:x}",Sha256::digest(&data)).eq_ignore_ascii_case(hash.trim()){return Err(bad("audio_sha256_mismatch"))}
    let _guard=a.writes.lock().await;
    let result=db(&a,move|s|s.save_audio(&mid,q.filename.as_deref().unwrap_or(""),&hash,&data)).await?.ok_or_else(||missing("meeting_not_found"))?;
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
#[tokio::main]
async fn main()->anyhow::Result<()>{
    let exe=std::env::current_exe()?.parent().unwrap_or(std::path::Path::new(".")).to_path_buf();
    let config=std::fs::read("appsettings.json").or_else(|_|std::fs::read(exe.join("appsettings.json"))).ok().map(|x|serde_json::from_slice::<Value>(&x)).transpose()?.unwrap_or(Value::Null);
    let root=PathBuf::from(setting(&config,"FLOW_HUB_DATA_ROOT","DataRoot",||exe.join("data").to_string_lossy().into_owned()));
    let knowledge=PathBuf::from(setting(&config,"FLOW_HUB_KNOWLEDGE_ROOT","KnowledgeRoot",||root.join("knowledge-export").to_string_lossy().into_owned()));
    let database=PathBuf::from(setting(&config,"FLOW_HUB_DATABASE","Database",||root.join("flow.db").to_string_lossy().into_owned()));
    let url=setting(&config,"FLOW_HUB_URLS","Urls",||"http://127.0.0.1:8790".into());
    let address=url.strip_prefix("http://").ok_or_else(||anyhow::anyhow!("FLOW_HUB_URLS must be a single http://host:port listener; use a reverse proxy for HTTPS"))?.trim_end_matches('/').replace("*:","0.0.0.0:").replace("+:","0.0.0.0:");
    let store=Arc::new(Store{database,knowledge});store.init()?;
    let token=std::env::var("FLOW_HUB_APP_TOKEN").unwrap_or_default();
    if token.trim().is_empty(){eprintln!("Warning: FlowHub v1 authentication disabled");}
    let (bus,_)=broadcast::channel(2048);
    let state=App{store,token:Arc::new(token),bus,writes:Arc::new(Mutex::new(()))};
    let app=Router::new().route("/healthz",get(health)).route("/v1/devices",get(devices).post(device)).route("/v1/sync/pull",get(pull)).route("/v1/sync/push",post(push)).route("/v1/meetings",get(meetings).post(create_meeting)).route("/v1/meetings/{mid}/audio",get(download).post(upload).layer(DefaultBodyLimit::max(256*1024*1024))).route("/v1/events/ws",get(websocket)).layer(middleware::from_fn_with_state(state.clone(),auth)).with_state(state);
    let listener=tokio::net::TcpListener::bind(&address).await?;
    println!("FlowHub Rust listening on {}",listener.local_addr()?);
    axum::serve(listener,app).with_graceful_shutdown(async{let _=tokio::signal::ctrl_c().await;}).await?;
    Ok(())
}
